# Read-only authorized file root

`tests/files_permissions.rs` runs the file API against a temporary authorized root owned by the test process. It makes the root mode `0555` and the fixture file mode `0444`, then verifies that listing, text reads, and downloads work while upload, atomic save, directory creation, move, and delete return `403 file_permission_denied`. It checks the original file and path remain unchanged, no upload temporary file remains, and the audit journal contains an attempt record for each write operation. The test requires a non-root Unix user and restores the root mode in a drop guard before the temporary directory is removed.

Run the focused behavior check on the current Unix host with:

```sh
cargo test --offline --locked --test files_permissions
```

The Linux acceptance matrix also runs this integration test as one of its named scenarios. Run it from an ordinary user on native Linux and save its report inside the task artifact directory:

```sh
python3 scripts/acceptance/files_matrix.py --report .artifacts/task-loop/V03R/files-matrix.json
```

The matrix records the OS, architecture, and effective UID. A macOS run, root execution, missing Rust tools, failed permission preflight, or empty test result is `unverified` with a non-zero exit status; it cannot be counted as Linux acceptance. The mode-bit probe only checks whether the host can establish the test precondition. The named Rust scenario supplies the application behavior evidence.
