//! Per-executable command hint extraction.
//!
//! The collector reads at most [`MAX_COMMAND_LINE_BYTES`] from
//! `/proc/<pid>/cmdline` and dispatches on the executable basename to an
//! interpreter-specific extractor. Each extractor knows how to skip its own
//! option shape and locate the business entry point, then returns only a
//! basename (never a path or an argument list) after character whitelist and
//! length checks. Unrecognized executables, inline code, unrecognized option
//! shapes, and unreadable or re-used PIDs all yield no hint.

#[cfg(target_os = "linux")]
use std::{fs::File, io::Read, os::unix::ffi::OsStrExt, path::Path};

#[cfg(target_os = "linux")]
const MAX_COMMAND_LINE_BYTES: u64 = 4096;
#[cfg(target_os = "linux")]
const MAX_HINT_CHARS: usize = 80;

/// Extract a safe command hint for `pid`, dispatching on the executable name.
///
/// Returns `None` when the executable has no extractor, the cmdline cannot be
/// read, or the arguments do not match a safe script-entry shape.
#[cfg(target_os = "linux")]
pub(super) fn command_hint(pid: u32) -> Option<String> {
    let raw = read_cmdline(pid)?;
    let mut args = raw.split(|byte| *byte == 0);
    let executable = args.next()?;
    let executable = Path::new(std::ffi::OsStr::from_bytes(executable))
        .file_name()?
        .to_str()?;
    let args: Vec<&[u8]> = args.filter(|arg| !arg.is_empty()).collect();
    extract_hint(executable, &args)
}

/// Whether the process (comm) name has a hint extractor. Only these processes
/// pay for the bounded `/proc/<pid>/cmdline` read; the comm name may differ
/// from the cmdline basename, but the extractor re-validates it.
#[cfg(target_os = "linux")]
pub(super) fn supports_executable(name: &str) -> bool {
    matches!(
        name,
        "node"
            | "nodejs"
            | "deno"
            | "bun"
            | "python"
            | "python2"
            | "python3"
            | "pypy"
            | "pypy3"
            | "java"
            | "ruby"
            | "jruby"
            | "perl"
            | "php"
            | "php-cli"
            | "bash"
            | "sh"
            | "zsh"
            | "dash"
            | "ksh"
            | "dotnet"
            | "tini"
            | "busybox"
    )
}

#[cfg(target_os = "linux")]
fn read_cmdline(pid: u32) -> Option<Vec<u8>> {
    let mut command_line = Vec::with_capacity(MAX_COMMAND_LINE_BYTES as usize);
    File::open(format!("/proc/{pid}/cmdline"))
        .ok()?
        .take(MAX_COMMAND_LINE_BYTES)
        .read_to_end(&mut command_line)
        .ok()?;
    Some(command_line)
}

/// Dispatch table: executable basename → extractor. Adding support for a new
/// interpreter means adding a match arm plus a focused extractor below; the
/// shared sanitization in [`basename_hint`] always applies afterwards.
#[cfg(target_os = "linux")]
fn extract_hint(executable: &str, args: &[&[u8]]) -> Option<String> {
    let hint = match executable {
        "node" | "nodejs" => extract_script(args, SCRIPT_EXTENSIONS),
        "deno" | "bun" => extract_deno_bun(args),
        "python" | "python2" | "python3" | "pypy" | "pypy3" => extract_python(args),
        "java" => extract_java(args),
        "ruby" | "jruby" => extract_ruby(args),
        "perl" => extract_perl(args),
        "php" | "php-cli" => extract_php(args),
        "bash" | "sh" | "zsh" | "dash" | "ksh" => extract_shell(args),
        "dotnet" => extract_dotnet(args),
        "tini" => return extract_tini(args),
        "busybox" => return extract_busybox(args),
        _ => None,
    }?;
    basename_hint(hint)
}

#[cfg(target_os = "linux")]
const SCRIPT_EXTENSIONS: &[&[u8]] = &[b"js", b"mjs", b"cjs", b"ts", b"mts", b"cts"];

/// First argument is a script path; anything else (options, inline code) is
/// not a safe hint.
#[cfg(target_os = "linux")]
fn extract_script<'a>(args: &[&'a [u8]], extensions: &[&[u8]]) -> Option<&'a [u8]> {
    let script = *args.first()?;
    if script.first() == Some(&b'-') {
        return None;
    }
    has_extension(script, extensions).then_some(script)
}

/// `deno run --allow-net server.ts`, `bun run dev`, `bun index.ts`.
#[cfg(target_os = "linux")]
fn extract_deno_bun<'a>(args: &[&'a [u8]]) -> Option<&'a [u8]> {
    let rest = match *args.first()? {
        b"run" | b"x" | b"task" => args.get(1..)?,
        _ => args,
    };
    let script = rest.iter().find(|arg| !arg.starts_with(b"-"))?;
    has_extension(
        script,
        &[b"js", b"mjs", b"cjs", b"ts", b"mts", b"cts", b"jsx", b"tsx"],
    )
    .then_some(script)
}

/// `python3 -u /opt/app.py`, but never `-c`, `-m`, or `-` (stdin).
#[cfg(target_os = "linux")]
fn extract_python<'a>(args: &[&'a [u8]]) -> Option<&'a [u8]> {
    let mut index = 0;
    while let Some(arg) = args.get(index) {
        match *arg {
            b"-c" | b"-m" | b"-" | b"--" => return None,
            b"-W" | b"-X" | b"--check-hash-based-pycs" => index += 2,
            b"-OO" | b"-O" => index += 1,
            _ if arg.starts_with(b"-") => index += 1,
            script => return has_extension(script, &[b"py", b"pyw"]).then_some(script),
        }
    }
    None
}

/// Only the `-jar app.jar` shape yields a hint; classpath-based launches
/// (`-cp`, main class names) expose too many internal details to summarize.
#[cfg(target_os = "linux")]
fn extract_java<'a>(args: &[&'a [u8]]) -> Option<&'a [u8]> {
    let index = args.iter().position(|arg| *arg == b"-jar")?;
    let jar = args.get(index + 1)?;
    if jar.starts_with(b"-") {
        return None;
    }
    has_extension(jar, &[b"jar"]).then_some(jar)
}

#[cfg(target_os = "linux")]
fn extract_ruby<'a>(args: &[&'a [u8]]) -> Option<&'a [u8]> {
    let script = args.iter().find(|arg| !arg.starts_with(b"-"))?;
    if matches!(*script, b"-e" | b"--eval") {
        return None;
    }
    has_extension(script, &[b"rb", b"rake"]).then_some(script)
}

/// Perl options like `-0777` must not be mistaken for a script path.
#[cfg(target_os = "linux")]
fn extract_perl<'a>(args: &[&'a [u8]]) -> Option<&'a [u8]> {
    let script = args
        .iter()
        .find(|arg| !arg.starts_with(b"-") || arg.iter().all(|byte| byte.is_ascii_digit()))?;
    if matches!(*script, b"-e" | b"-E") {
        return None;
    }
    has_extension(script, &[b"pl", b"pm", b"t"]).then_some(script)
}

#[cfg(target_os = "linux")]
fn extract_php<'a>(args: &[&'a [u8]]) -> Option<&'a [u8]> {
    let mut index = 0;
    while let Some(arg) = args.get(index) {
        match *arg {
            b"-r" | b"-R" | b"-B" | b"-E" => return None,
            b"-f" | b"--file" => {
                let script = args.get(index + 1)?;
                return has_extension(script, &[b"php"]).then_some(script);
            }
            _ if arg.starts_with(b"-") => index += 1,
            script => return has_extension(script, &[b"php"]).then_some(script),
        }
    }
    None
}

/// `bash /opt/deploy.sh` hints; `bash -c`, `bash -s`, and interactive shells
/// do not.
#[cfg(target_os = "linux")]
fn extract_shell<'a>(args: &[&'a [u8]]) -> Option<&'a [u8]> {
    let script = args.first()?;
    if script.starts_with(b"-") {
        return None;
    }
    has_extension(script, &[b"sh", b"bash", b"zsh", b"ksh"]).then_some(script)
}

#[cfg(target_os = "linux")]
fn extract_dotnet<'a>(args: &[&'a [u8]]) -> Option<&'a [u8]> {
    let dll = args.first()?;
    if dll.starts_with(b"-") {
        return None;
    }
    has_extension(dll, &[b"dll"]).then_some(dll)
}

/// `tini -- /exec-daemon/node index.js` re-dispatches on the wrapped command.
#[cfg(target_os = "linux")]
fn extract_tini(args: &[&[u8]]) -> Option<String> {
    let rest = match *args.first()? {
        b"--" => args.get(1..)?,
        _ => args,
    };
    let wrapped = rest.first()?;
    let executable = Path::new(std::ffi::OsStr::from_bytes(wrapped))
        .file_name()?
        .to_str()?;
    extract_hint(executable, rest.get(1..).unwrap_or(&[]))
}

/// `busybox sh /init.sh` re-dispatches on the applet.
#[cfg(target_os = "linux")]
fn extract_busybox(args: &[&[u8]]) -> Option<String> {
    let applet = args.first()?;
    let executable = Path::new(std::ffi::OsStr::from_bytes(applet))
        .file_name()?
        .to_str()?;
    extract_hint(executable, args.get(1..).unwrap_or(&[]))
}

#[cfg(target_os = "linux")]
fn has_extension(path: &[u8], extensions: &[&[u8]]) -> bool {
    let file_name = match path.rsplit(|byte| *byte == b'/').next() {
        Some(name) => name,
        None => return false,
    };
    let extension = match file_name.rsplit(|byte| *byte == b'.').next() {
        Some(extension) if extension != file_name => extension,
        _ => return false,
    };
    extensions
        .iter()
        .any(|allowed| extension.eq_ignore_ascii_case(allowed))
}

/// Keep only the basename, require a safe character set, and cap the length.
#[cfg(target_os = "linux")]
fn basename_hint(path: &[u8]) -> Option<String> {
    let file_name = path.rsplit(|byte| *byte == b'/').next()?;
    let file_name = String::from_utf8_lossy(file_name);
    if !file_name
        .chars()
        .all(|character| character.is_alphanumeric() || "._-".contains(character))
    {
        return None;
    }
    let hint = file_name.chars().take(MAX_HINT_CHARS).collect::<String>();
    (!hint.trim().is_empty()).then_some(hint)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    fn hint(executable: &str, args: &[&str]) -> Option<String> {
        let bytes: Vec<&[u8]> = args.iter().map(|arg| arg.as_bytes()).collect();
        extract_hint(executable, &bytes)
    }

    #[test]
    fn node_script_shapes() {
        assert_eq!(
            hint("node", &["/opt/bot/index.js"]).as_deref(),
            Some("index.js")
        );
        assert_eq!(hint("nodejs", &["server.ts"]).as_deref(), Some("server.ts"));
        assert_eq!(hint("node", &["-e", "console.log(1)"]), None);
        assert_eq!(hint("node", &["--inspect", "app.js"]), None);
        assert_eq!(hint("node", &[]), None);
    }

    #[test]
    fn deno_and_bun_skip_run_subcommand_and_flags() {
        assert_eq!(
            hint("deno", &["run", "--allow-net", "server.ts"]).as_deref(),
            Some("server.ts")
        );
        assert_eq!(hint("bun", &["index.tsx"]).as_deref(), Some("index.tsx"));
        assert_eq!(hint("deno", &["run"]), None);
    }

    #[test]
    fn python_skips_flags_but_not_inline_or_module_modes() {
        assert_eq!(
            hint("python3", &["-u", "-O", "/srv/worker.py"]).as_deref(),
            Some("worker.py")
        );
        assert_eq!(
            hint("python3", &["-W", "ignore", "tool.py"]).as_deref(),
            Some("tool.py")
        );
        assert_eq!(hint("python3", &["-c", "print(1)"]), None);
        assert_eq!(hint("python3", &["-m", "http.server"]), None);
        assert_eq!(hint("python3", &["-"]), None);
        assert_eq!(hint("pypy3", &["run.txt"]), None);
    }

    #[test]
    fn java_only_hints_dash_jar() {
        assert_eq!(
            hint(
                "java",
                &[
                    "-Xmx2g",
                    "-Dspring.profiles.active=prod",
                    "-jar",
                    "/srv/app.jar"
                ]
            )
            .as_deref(),
            Some("app.jar")
        );
        assert_eq!(hint("java", &["-jar"]), None);
        assert_eq!(hint("java", &["-cp", "lib/*", "com.acme.Main"]), None);
    }

    #[test]
    fn ruby_perl_php_shell_dotnet_entry_points() {
        assert_eq!(
            hint("ruby", &["-w", "server.rb"]).as_deref(),
            Some("server.rb")
        );
        assert_eq!(
            hint("perl", &["-0777", "script.pl"]).as_deref(),
            Some("script.pl")
        );
        assert_eq!(hint("perl", &["-e", "1"]), None);
        assert_eq!(
            hint("php", &["-f", "artisan.php"]).as_deref(),
            Some("artisan.php")
        );
        assert_eq!(
            hint("php", &["artisan.php"]).as_deref(),
            Some("artisan.php")
        );
        assert_eq!(hint("php", &["-r", "echo 1;"]), None);
        assert_eq!(
            hint("bash", &["/opt/deploy.sh"]).as_deref(),
            Some("deploy.sh")
        );
        assert_eq!(hint("bash", &["-c", "rm -rf /"]), None);
        assert_eq!(hint("dotnet", &["App.dll"]).as_deref(), Some("App.dll"));
    }

    #[test]
    fn tini_redispatches_wrapped_command() {
        assert_eq!(
            hint(
                "tini",
                &["--", "/exec-daemon/node", "/exec-daemon/index.js", "serve"]
            )
            .as_deref(),
            Some("index.js")
        );
        assert_eq!(hint("tini", &["--", "/bin/sleep", "infinity"]), None);
    }

    #[test]
    fn sanitization_rejects_paths_and_unsafe_characters() {
        assert_eq!(
            hint("node", &["../escape.js"]).as_deref(),
            Some("escape.js")
        );
        assert_eq!(hint("node", &["weird name.js"]), None);
        assert_eq!(hint("node", &["name\n.js"]), None);
        assert_eq!(hint("sshd", &["/usr/sbin/sshd"]), None);
        let long = format!("{}.js", "a".repeat(200));
        let hint = hint("node", &[long.as_str()]).unwrap();
        assert_eq!(hint.len(), MAX_HINT_CHARS);
    }
}
