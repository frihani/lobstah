use crate::error::{HarnessError, refuse};
use crate::sandbox::{ENV_KEYS, Output, Sandbox, validate_env, wait_for};
use std::fs::{self, File};
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// The variables that point `setup` away from the real service manager and the real service directory.
const SERVICE_KEYS: [&str; 3] = ["LOBSTAH_LAUNCHCTL", "LOBSTAH_SYSTEMCTL", "LOBSTAH_SERVICE_DIR"];

/// A fake service manager and a service directory, both inside the sandbox.
#[derive(Debug, Clone)]
pub struct ServiceBox {
    /// The service directory that `setup` writes to.
    pub dir: PathBuf,
    /// The fake program. It stands in for `launchctl` and `systemctl`.
    pub manager: PathBuf,
    /// The fake appends each call here: one argument per line, then `---`.
    pub log: PathBuf,
    /// A file `<exit_dir>/exit.<verb>` holding a number makes the fake exit with it for that verb.
    pub exit_dir: PathBuf,
}

/// Options for one `setup` run.
#[derive(Debug, Clone, Default)]
pub struct SetupOpts {
    /// A directory used as `PATH`. It must be inside the sandbox. The default is the sandbox `p` directory.
    pub path: Option<PathBuf>,
    /// Sets `LOBSTAH_SERVICE_LABEL`.
    pub label_env: Option<String>,
    /// Sets `LOBSTAH_SETUP_RETRY_MS`. The default is 0, so a run never waits between tries.
    pub retry_ms: Option<u64>,
    /// Sandbox variables to leave out of the environment.
    pub unset: Vec<String>,
}

fn inside(root: &Path, p: &Path) -> bool {
    p.starts_with(root) && !p.components().any(|c| c == Component::ParentDir)
}

impl ServiceBox {
    /// Every recorded call as its list of arguments.
    pub fn calls(&self) -> Vec<Vec<String>> {
        let text = fs::read_to_string(&self.log).unwrap_or_default();
        let blocks: Vec<&str> = text.split("---\n").collect();
        let complete = blocks.len().saturating_sub(1);
        blocks.iter().take(complete).map(|b| b.lines().map(str::to_owned).collect()).collect()
    }

    /// Make the fake exit with `code` for the first `times` calls of `verb`, then exit 0.
    pub fn fail_first(&self, verb: &str, code: i32, times: u32) -> Result<(), HarnessError> {
        fs::write(self.exit_dir.join(format!("first.{verb}")), format!("{code} {times}"))?;
        Ok(())
    }

    /// Make the fake exit with `code` when its verb is `verb`.
    pub fn exit_with(&self, verb: &str, code: i32) -> Result<(), HarnessError> {
        fs::write(self.exit_dir.join(format!("exit.{verb}")), code.to_string())?;
        Ok(())
    }
}

impl Sandbox {
    /// Create the service directory path and the fake manager inside the sandbox. The directory is not created.
    pub fn service_box(&self) -> Result<ServiceBox, HarnessError> {
        let root = self.root();
        if root.to_string_lossy().contains('\'') {
            return refuse("the sandbox path holds a single quote");
        }
        let (bin, exit_dir) = (root.join("m"), root.join("m-exit"));
        fs::create_dir(&bin)?;
        fs::create_dir(&exit_dir)?;
        let log = root.join("manager-calls.log");
        let manager = bin.join("fake-manager");
        let body = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" >> '{log}'\necho '---' >> '{log}'\nverb=$1\n[ \"$verb\" = --user ] && verb=$2\nfirst='{exit}'/first.$verb\nif [ -f \"$first\" ]; then read code times < \"$first\"; seen=0; [ -f '{exit}'/seen.$verb ] && read seen < '{exit}'/seen.$verb; if [ \"$seen\" -lt \"$times\" ]; then echo $((seen+1)) > '{exit}'/seen.$verb; echo \"fake manager: $verb failed\" >&2; exit \"$code\"; fi; fi\nf='{exit}'/exit.$verb\nif [ -f \"$f\" ]; then echo \"fake manager: $verb failed\" >&2; exit \"$(/bin/cat \"$f\")\"; fi\nexit 0\n",
            log = log.display(),
            exit = exit_dir.display()
        );
        fs::write(&manager, body)?;
        fs::set_permissions(&manager, fs::Permissions::from_mode(0o700))?;
        Ok(ServiceBox { dir: root.join("svc"), manager, log, exit_dir })
    }

    /// Run `<binary> setup ...` with every service override pointed into the sandbox.
    ///
    /// The run is refused unless the three overrides are inside the sandbox and the first argument is `setup`.
    pub fn setup(&self, svc: &ServiceBox, args: &[&str], opts: &SetupOpts) -> Result<Output, HarnessError> {
        self.setup_input(svc, args, opts, None)
    }

    /// Like `setup`, with `input` waiting on stdin as a file. That is not a terminal.
    pub fn setup_input(
        &self,
        svc: &ServiceBox,
        args: &[&str],
        opts: &SetupOpts,
        input: Option<&str>,
    ) -> Result<Output, HarnessError> {
        if args.first() != Some(&"setup") || args.iter().any(|a| ["daemon", "import"].contains(a)) {
            return refuse("setup runs only as `setup` with its own flags");
        }
        let root = self.root();
        for p in [&svc.dir, &svc.manager] {
            if !inside(root, p) {
                return refuse(format!("{} is outside the sandbox root", p.display()));
            }
        }
        let path = opts.path.clone().unwrap_or_else(|| self.path_dir()).to_string_lossy().into_owned();
        let with_path: Vec<(String, String)> =
            self.env.iter().map(|(k, v)| (k.clone(), if k == "PATH" { path.clone() } else { v.clone() })).collect();
        let real_home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        validate_env(&with_path, root, &real_home, None)?;
        if let Some(bad) = opts.unset.iter().find(|k| !ENV_KEYS.contains(&k.as_str()) || *k == "PATH" || *k == "HOME") {
            return refuse(format!("{bad} cannot be unset"));
        }
        let kept: Vec<&(String, String)> = with_path.iter().filter(|(k, _)| !opts.unset.contains(k)).collect();
        let manager = svc.manager.to_string_lossy().into_owned();
        let extra = [
            (SERVICE_KEYS[0], manager.clone()),
            (SERVICE_KEYS[1], manager),
            (SERVICE_KEYS[2], svc.dir.to_string_lossy().into_owned()),
        ];
        let retry = ("LOBSTAH_SETUP_RETRY_MS", opts.retry_ms.unwrap_or(0).to_string());
        let label = opts.label_env.iter().map(|l| ("LOBSTAH_SERVICE_LABEL", l.clone()));
        let name = crate::sandbox::unique_name();
        let (out_path, err_path) = (root.join(format!("setup-{name}.out")), root.join(format!("setup-{name}.err")));
        let stdin = match input {
            Some(text) => {
                let in_path = root.join(format!("setup-{name}.in"));
                fs::write(&in_path, text)?;
                Stdio::from(File::open(&in_path)?)
            }
            None => Stdio::null(),
        };
        let child = Command::new(&self.bin)
            .args(args)
            .env_clear()
            .envs(kept.iter().map(|(k, v)| (k, v)))
            .envs(extra.iter().map(|(k, v)| (k, v)))
            .envs(label)
            .env(retry.0, &retry.1)
            .current_dir(root.join("w"))
            .stdin(stdin)
            .stdout(Stdio::from(File::create(&out_path)?))
            .stderr(Stdio::from(File::create(&err_path)?))
            .spawn()?;
        let status = wait_for(child, Duration::from_secs(20))?;
        let read = |p: &Path| fs::read(p).map(|b| String::from_utf8_lossy(&b).into_owned());
        Ok(Output { status, stdout: read(&out_path)?, stderr: read(&err_path)? })
    }
}
