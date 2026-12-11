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
