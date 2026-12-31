# Bot VM Ops npm launcher

This directory is a private development template, not a published package.
The release preparation script supplies exact-version optional dependencies
containing the Linux x64 and arm64 native binaries. No install lifecycle script,
Rust compiler, sudo, or system service is needed to install the package.

The shell launcher uses Node briefly to locate the platform package, then
executes the native binary. Node does not remain as a parent of the service.
Arguments, exit codes, standard streams, and signals go directly to the binary.

`bot-vm-ops update --check` checks the public registry. `bot-vm-ops update`
updates the same global npm prefix with optional dependencies enabled and
lifecycle scripts disabled. `--version X.Y.Z` selects an exact stable version;
`--json` emits a schema-versioned result. Restart the service after updating.
Keep application data and credentials outside the npm prefix.

For long-term operation, follow the native program's documentation and the
host platform's process and persistence policies. npm installation does not
promise that a background process survives virtual-machine resets.
