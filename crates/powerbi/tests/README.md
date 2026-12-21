# Power BI reader fixtures

The project trees, names and payloads in these tests are invented.
These invented values identify no real host, account, share or file:

- `""` (empty connection string).
- `invented\nα🔸` (connection string; `\n` denotes one decoded line break).
- `invented-value` (connection string).
- `/Example.SemanticModel` (absolute model path).
- `C:/Example.SemanticModel` (absolute model path).

Tests check that the reader does not retain connection values or echo absolute pointers.

`windows_link_is_not_opened` prints `SKIPPED` if Windows denies symbolic link creation.
Set `RFM_PBI_REQUIRE_WINDOWS_FIXTURES=1` to make that denial fail the test instead.
This setting only governs the symbolic link test's privilege skip.

## Exporting reference inputs

Set `RFM_PBI_FIXTURE_DIR` to a new directory whose parent already exists, then run:

```text
cargo test -p rfm-testkit --test powerbi --locked -- --exact dump_fixtures --ignored
```

Each subdirectory is one synthetic project and takes its name from its builder in
[`rfm_testkit::powerbi`](../../testkit/src/powerbi.rs). The dump preserves file bytes and empty
directories. It does not overwrite an existing directory or read any sample files.
