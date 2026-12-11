# Field test on a Velocity/Paper snapshot

This test asks whether a retriever can supply the source records required to compare the backend port declared by Velocity with the one declared by Paper. For forced hostnames it also requires the configured first backend alias. Results describe file declarations. A port translation, runtime override or unavailable first backend can change live behavior.

Build the branch's server once in the ARW checkout. The workflow needs Python 3.11+ with SQLite FTS5, a Rust toolchain and the repository's Linux lld linker. The test uses two fresh local ARW instances in succession. It needs no model or GPU.

```bash
CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_DEV_OPT_LEVEL=0 cargo build --locked -j1 -p arw-server
python3 scripts/field_tests/velocity_evidence.py --demo --output demo.json
```

For a real test, use local copies of your active Velocity config and each Paper backend's server.properties. Replace the paths and aliases below. Read the actual alias names from Velocity's servers table. The CLI association between each alias and its properties file is operator-supplied evidence.

```bash
python3 scripts/field_tests/velocity_evidence.py \
  --velocity /path/to/velocity.toml \
  --backend hub=/path/to/hub/server.properties \
  --backend minigames=/path/to/minigames/server.properties \
  --backend vanilla=/path/to/vanilla/server.properties \
  --output servah-evidence.json
```

Only the configured aliases, forced hostnames, declared ports, source references and retrieval results enter the test records. The JSON may identify your infrastructure. Everything runs on loopback and the test creates disposable ARW databases. An output path must be new.

Each case includes independent parser-derived expected values. The keyed join starts with the known entity and follows configuration references. SQLite ranks the base facts by BM25. The two ARW conditions use identical base facts, questions and selection settings. The second ARW instance also creates native story threads and membership links for backend aliases. This compares the complete topic feature (extra records plus edges); it does not isolate the effect of an individual edge. Three records is an experimental retrieval setting. The returned record count is logged for the native conditions.

Check `source_complete` as well as `decision`. A useful answer needs each source record, even if a guess would give the right verdict. The evaluator computes the answer from the selected records and abstains when a necessary record or literal port is missing. `expansions` counts graph candidates explored; a candidate may not enter the selected context. `needs_more` records ARW's own coverage assessment.

A useful second run is to copy the same files to a temporary directory, change one Paper port in the **copy**, and repeat into a different JSON file. The keyed result for that alias must flip between equal and different, and unrelated direct alias cases must keep their values. Next use a separate copy without a declared port to exercise abstention. This experiment measures evidence recovery; it makes no claim about general reasoning, model quality, cost or latency.

## Optional local model comparison

With a field report and a llama.cpp server running on the same machine, replay the same questions with different evidence. For example, after creating `demo.json`, start a server with your existing instruct GGUF in a separate terminal. These CPU settings were used with Qwen2.5-0.5B-Instruct Q4_K_M and llama.cpp b6700.

```bash
llama-server -m /path/to/model.gguf -ngl 0 -c 1024 -b 128 -ub 128 -t 3 -tb 3 -np 1 --host 127.0.0.1 --port 8080
```

```bash
python3 scripts/field_tests/velocity_reader.py demo.json --port 8080 --output reader.jsonl
```

Each question generates six separate requests. The reader must return the exact pair of declared ports, using null for a missing value. The answer key stays with the grader. The JSON Lines file records the evidence IDs, raw reply, exact grade, source completeness and server-reported usage per request. A grounded exact answer needs both the correct pair and every required source record. The full-context control contains every parsed fact. It excludes comments and raw config boilerplate. Logical token counts include the system prompt, question and completion. A server with a different model, template or build can give different results.

### Synthetic route-change check

The test used three backends. The Velocity and Paper port pairs were cedar (31472, 31472), birch (32108, 32109), and oak (31951, absent). The proxy addresses used localhost. Each properties file contained only its port declaration, except oak, which contained only `motd=standby`. The first snapshot routed `game.example.invalid` to cedar. The second changed only that route to birch. Each runner invocation queried three backends and the hostname. The table counts the three direct questions once and the hostname question in both snapshots. All five cases for each method used the same greedy reader and prompt.

| Evidence supplied to the reader | Complete sources / 5 | Grounded exact / 5 | Input + output tokens |
| --- | ---: | ---: | ---: |
| All seven facts | 5 | 1 | 982 |
| Empty | 0 | 0 | 491 |
| SQLite BM25 | 3 | 1 | 743 |
| ARW records | 3 | 1 | 708 |
| ARW records with topics | 0 | 0 | 567 |
| Known entity and configuration references | 5 | 4 | 688 |

The known-entity join followed the changed route in both snapshots. Its ordinary deterministic comparison uses zero model calls. A model reading the joined records got both route questions right but missed one direct question. The topic arm emitted one exact answer without complete supporting evidence. This small synthetic check measures declared configuration only. A natural-language system would also have to identify the intended entity.
