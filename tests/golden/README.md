# Golden Snapshots (`tests/golden`)

Deterministic snapshot fixtures for the canonical BPMN compiler:

- Input BPMN/DMN files organized by source dialect (e.g., `zeebe/`, `flowable/`, `bpmp/`).
- Expected canonical model, WIR artifact hash/structure, and `ConversionReport` diagnostics.
- Refactoring PRs (such as compiler module splits) must keep golden WIR hashes byte-identical.
