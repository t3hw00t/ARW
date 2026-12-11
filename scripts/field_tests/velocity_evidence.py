#!/usr/bin/env python3
"""Compare evidence retrieval on local Velocity/Paper config snapshots (Python 3.11+)."""
import argparse
import contextlib
import json
import os
from pathlib import Path
import re
import secrets
import socket
import sqlite3
import subprocess
import sys
import tempfile
import time
import tomllib
import urllib.error
import urllib.request
from urllib.parse import urlsplit

HTTP = urllib.request.build_opener(urllib.request.ProxyHandler({}))

def port_value(value):
    if value and re.fullmatch(r"[0-9]{1,5}", value) and 0 < int(value) < 65536:
        return int(value)
    return None

def paper_port(path):
    # Restrict the pilot to ordinary literal Java properties. An escaped key
    # or continuation could change the effective setting; keep that uncertain.
    result = None
    for lineno, raw in enumerate(path.read_bytes().decode("latin-1").splitlines(), 1):
        line = raw.lstrip()
        if not line or line.startswith(("#", "!")):
            continue
        key = re.split(r"[\s:=]", line, 1)[0]
        if line.endswith("\\") or "\\" in key:
            return None, "unsupported property syntax"
        match = re.fullmatch(r"server-port(?:\s*[:=]\s*|\s+)(.*)", line)
        if match or line == "server-port":
            result = (port_value(match[1].strip()) if match else None, f"line {lineno}")
    return result if result is not None else (None, "no literal server-port")

def proxy_port(address):
    if not isinstance(address, str):
        return None
    try:
        target = urlsplit("//" + address)
        if target.hostname and target.path == "" and not target.query and not target.fragment and not target.username:
            return port_value(str(target.port))
    except ValueError:
        pass
    return None

def snapshot(velocity, backends):
    config = tomllib.loads(velocity.read_text(encoding="utf-8"))
    servers = config.get("servers", {})
    facts, cases = {}, []
    for alias, address in servers.items():
        if alias == "try" or not isinstance(address, str):
            continue
        value = proxy_port(address)
        key = f"proxy/{alias}"
        facts[key] = dict(alias=alias, value=value, source=f"velocity.toml [servers].{alias}",
                          text=f"Velocity backend {alias} declared destination port {value}.")
    for alias, path in backends.items():
        if f"proxy/{alias}" not in facts:
            raise ValueError(f"No such backend in Velocity [servers]: {alias}")
        value, where = paper_port(path)
        facts[f"paper/{alias}"] = dict(alias=alias, value=value,
                    source=f"{alias}/server.properties {where}",
                    text=f"Paper backend {alias} server-port declared value {value}.")
    for host, aliases in config.get("forced-hosts", {}).items():
        if not isinstance(aliases, list) or not aliases or not isinstance(aliases[0], str):
            continue
        alias = aliases[0]
        key = f"host/{host}"
        facts[key] = dict(alias=alias, value=alias, source=f"velocity.toml [forced-hosts].{host}",
                    text=f"Velocity hostname {host} first configured backend alias {alias}.")
        cases.append((f"Do the first backend's declared proxy and Paper ports agree for hostname {host}?",
                      alias, [key]))
    for alias in backends:
        cases.append((f"Do the Velocity destination and Paper server-port agree for {alias}?",alias,[]))
    if not cases:
        raise ValueError("No cases. Supply at least one --backend alias=/path/to/server.properties.")
    output = []
    for question, alias, route in cases:
        needed = route + [f"proxy/{alias}", f"paper/{alias}"]
        a, b = (facts.get(k, {}).get("value") for k in needed[-2:])
        expected = "unknown" if a is None or b is None else ("equal" if a == b else "different")
        output.append(dict(question=question, start_key=needed[0], required=needed, proxy_port=a, paper_port=b, expected=expected))
    return facts, output

@contextlib.contextmanager
def instance(binary, root):
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    token = secrets.token_hex(32)
    env = {k:v for k,v in os.environ.items() if not k.startswith("ARW_")}
    env.update(ARW_BIND="127.0.0.1", ARW_PORT=str(port), ARW_ADMIN_TOKEN=token,
               ARW_DEBUG="0", ARW_KERNEL_ENABLE="1", ARW_LLMLINGUA_AUTO_INSTALL="0", ARW_WORKERS="1")
    for name in ("STATE", "DATA", "LOGS", "CACHE"):
        directory = root / name
        directory.mkdir()
        env[f"ARW_{name}_DIR"] = str(directory)
    def api(path, body=None):
        data = None if body is None else json.dumps(body).encode()
        req = urllib.request.Request(f"http://127.0.0.1:{port}{path}", data,
                            {"Authorization":"Bearer "+token, "Content-Type":"application/json"})
        with HTTP.open(req, timeout=15) as response:
            return json.load(response)
    with (root/"server.log").open("w") as log:
        proc = subprocess.Popen([str(binary.resolve())], cwd=root, env=env,
                                stdout=log, stderr=subprocess.STDOUT)
        try:
            for _ in range(120):
                if proc.poll() is not None:
                    raise RuntimeError("Diagnostic server exited before becoming healthy")
                try:
                    api("/healthz")
                    break
                except OSError:
                    time.sleep(.25)
            else:
                raise RuntimeError("Diagnostic server did not become healthy in 30 seconds")
            yield api
        finally:
            proc.terminate()
            try:
                proc.wait(5)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()

def score(facts, case, keys):
    selected = {key: facts[key] for key in keys}
    start_key = case["start_key"]
    start = selected.get(start_key)
    decision = "unknown"
    if start is not None:
        alias = start["value"] if start_key.startswith("host/") else start["alias"]
        proxy = selected.get(f"proxy/{alias}", {}).get("value")
        paper = selected.get(f"paper/{alias}", {}).get("value")
        if proxy is not None and paper is not None:
            decision = "equal" if proxy == paper else "different"
    return dict(selected=keys, source_complete=set(case["required"]).issubset(keys),
                decision=decision)

def compare(binary, facts, cases):
    db = sqlite3.connect(":memory:")
    db.execute("CREATE VIRTUAL TABLE facts USING fts5(key UNINDEXED, text)")
    db.executemany("INSERT INTO facts VALUES (?, ?)", [(k,v["text"]) for k,v in facts.items()])
    for case in cases:
        # Structured baseline: the fixture/CLI supplies an exact route entity.
        # Follow its declared backend alias; this step has no free-text intent parser.
        start_key = case["start_key"]
        start_fact = facts[start_key]
        alias = start_fact["value"] if start_key.startswith("host/") else start_fact["alias"]
        path = dict.fromkeys((start_key, f"proxy/{alias}", f"paper/{alias}"))
        case["keyed_join"] = score(facts, case, [key for key in path if key in facts])
        terms = dict.fromkeys(re.findall(r"[^\W_]+",case["question"].lower()))
        query = " OR ".join(f'"{term}"' for term in terms)
        keys = [r[0] for r in db.execute("SELECT key FROM facts WHERE facts MATCH ? ORDER BY rank, rowid LIMIT 3",(query,))]
        case["sqlite"] = score(facts,case,keys)
    for linked in (False,True):
        arm = "arw_topics" if linked else "arw_records"
        with tempfile.TemporaryDirectory(prefix="arw-field-") as tmp, instance(binary,Path(tmp)) as api:
            for key, fact in facts.items():
                body = dict(lane="semantic",key=key,kind="declared_setting",value={"field_key":key},
                            text=fact["text"],source={"snapshot_ref":fact["source"]},project_id="velocity-field-test")
                if linked:
                    body["topics"] = [{"name":"Backend "+fact["alias"],"relation":"configuration","weight":1.0}]
                api("/admin/memory/apply",body)
            for case in cases:
                ws = api("/context/assemble",dict(q=case["question"],proj="velocity-field-test",
                         lanes=["semantic","story_thread"],limit=3,expand_per_seed=3,max_iterations=1,
                         expand_query=False,stream=False,include_sources=True))["working_set"]
                keys = [v["value"]["field_key"] for v in ws["items"]
                        if isinstance(v.get("value"),dict) and "field_key" in v["value"]]
                result = score(facts,case,keys)
                result.update(returned=len(ws["items"]), expansions=ws["counts"]["expanded"],
                              needs_more=ws["coverage"]["needs_more"])
                case[arm] = result

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--arw",type=Path,default=Path("target/debug/arw-server"))
    parser.add_argument("--velocity",type=Path)
    parser.add_argument("--backend",action="append",default=[],metavar="ALIAS=FILE")
    parser.add_argument("--demo",action="store_true")
    parser.add_argument("--output",type=Path,help="Write a new JSON file with source references and results")
    args = parser.parse_args()
    if not args.arw.is_file(): parser.error("Build arw-server first or specify --arw.")
    with tempfile.TemporaryDirectory() as temp:
        if args.demo:
            if args.backend or args.velocity: parser.error("Choose either --demo or your local files.")
            root=Path(temp); velocity=root/"velocity.toml"
            velocity.write_text('[servers]\nhub="localhost:25581"\nsurvival="localhost:25583"\nlobby="localhost:25585"\ntry=["hub"]\n[forced-hosts]\n"play.example.invalid"=["survival","hub"]\n')
            backends = {}
            for alias, example in [("hub","server-port=25581"),("survival","server-port=25584"),("lobby","motd=Lobby")]:
                backends[alias]=root/alias;backends[alias].write_text(example+"\n")
        else:
            velocity=args.velocity;backends={}
            if not velocity or not args.backend:parser.error("Supply --velocity and at least one --backend or use --demo.")
            for spec in args.backend:
                alias, sep, path = spec.partition("=")
                if not alias or not sep or not path or alias in backends:parser.error("Expected a unique ALIAS=FILE.")
                backends[alias]=Path(path)
        facts,cases=snapshot(velocity,backends)
        compare(args.arw,facts,cases)
        payload=json.dumps(dict(demo=args.demo,facts=facts,cases=cases),indent=2)+"\n"
        if args.output:
            with args.output.open("x") as dest:dest.write(payload)
        else:sys.stdout.write(payload)

if __name__=="__main__":
    main()
