#!/usr/bin/env python3
"""Replay a velocity_evidence.py JSON report against a running local llama.cpp server.

    python3 scripts/field_tests/velocity_reader.py demo.json --port 8080 --output reader.jsonl

The model receives only the question and the selected fact texts. The all_facts
control uses the same parsed snapshot as every retriever. The keyed_join arm
starts with a known entity. Its deterministic decision is already in the input
report and costs zero inference tokens. Here we measure an optional model read.
"""
import argparse
import json
from pathlib import Path
import sys
import urllib.request


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args):
        return None


HTTP = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect())
SYSTEM = (
    "Use only the supplied records. Answer the question by returning a JSON array "
    "[Velocity destination port, Paper server-port] for the requested backend. "
    "Use an integer for each declared port and null for each unknown port. "
    "If the hostname cannot be resolved from the records, return [null,null]. "
    "Return the array only."
)


def grade(reply, gold):
    try:
        values = json.loads(reply)
    except (TypeError, ValueError):
        return False
    return (isinstance(values, list) and len(values) == 2
            and all(v is None or type(v) is int for v in values) and values == gold)


def run(report, args, dest):
    facts = report["facts"]
    for case in report["cases"]:
        arms = {"all_facts": list(facts), "empty": []}
        for arm in ("sqlite", "arw_records", "arw_topics", "keyed_join"):
            arms[arm] = case[arm]["selected"]
        for arm, selected in arms.items():
            records = "\n".join(facts[key]["text"] for key in selected)
            prompt = f"Records:\n{records}\n\nQuestion: {case['question']}"
            body = dict(model=args.model, temperature=0, seed=317, max_tokens=64,
                        messages=[dict(role="system", content=SYSTEM),
                                  dict(role="user", content=prompt)])
            req = urllib.request.Request(f"http://127.0.0.1:{args.port}/v1/chat/completions",
                                         json.dumps(body).encode(), {"Content-Type": "application/json"})
            with HTTP.open(req, timeout=180) as response:
                result = json.load(response)
            choice = result["choices"][0]
            reply = choice["message"]["content"]
            gold = [case["proxy_port"], case["paper_port"]]
            complete = set(case["required"]).issubset(selected)
            exact = grade(reply, gold)
            row = dict(question=case["question"], arm=arm, selected=selected,
                       gold=gold, reply=reply, source_complete=complete, exact=exact,
                       grounded_exact=exact and complete, model=result["model"],
                       finish=choice["finish_reason"], usage=result["usage"])
            dest.write(json.dumps(row) + "\n")
            dest.flush()


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("report", type=Path)
    parser.add_argument("--port", type=int, default=8080)
    parser.add_argument("--model", default="local", help="Model identifier accepted by the local server")
    parser.add_argument("--output", type=Path, help="New JSON Lines file (one row per call)")
    args = parser.parse_args()
    report = json.loads(args.report.read_text(encoding="utf-8"))
    if args.output:
        with args.output.open("x", encoding="utf-8") as dest:
            run(report, args, dest)
    else:
        run(report, args, sys.stdout)


if __name__ == "__main__":
    main()
