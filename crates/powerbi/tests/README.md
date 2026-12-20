# Power BI reader fixtures

The project trees, names and payloads in these tests are invented.
These invented values identify no real host, account, share or file:

- `""` (empty connection string).
- `invented\nα🔸` (connection string; `\n` denotes one decoded line break).
- `invented-value` (connection string).
- `/Example.SemanticModel` (absolute model path).
- `C:/Example.SemanticModel` (absolute model path).

Tests check that the reader does not retain connection values or echo absolute pointers.

To exercise a non-link reparse point on Windows, set `RFM_PBI_TEST_NON_LINK_REPARSE_FILE` to an invented file with that attribute and exact bytes `{}` followed by one line feed.
The reparse test prints `SKIPPED` if the variable is unset; the symbolic link test skips if Windows denies link creation.

## Exporting reference inputs

Set `RFM_PBI_FIXTURE_DIR` to a new directory whose parent already exists, then run:

```text
cargo test -p rfm-testkit --test powerbi --locked -- --exact dump_fixtures --ignored
```

Each subdirectory is one synthetic project and takes its name from its builder in
[`rfm_testkit::powerbi`](../../testkit/src/powerbi.rs). The dump preserves file bytes and empty
directories. It does not overwrite an existing directory or read any sample files.
