use crate::error::{HarnessError, refuse};
use crate::sandbox::{Output, Sandbox, unique_name, validate_env, wait_for};
use std::fs::{self, File};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// Options for one `doctor` run.
#[derive(Debug, Clone, Default)]
pub struct DoctorOpts {
    /// A directory used as `PATH`. It must be inside the sandbox. The default is the sandbox `p` directory.
    pub path: Option<PathBuf>,
    /// Sets `LOBSTAH_SERVICE_DIR`. It must be inside the sandbox.
    pub service_dir: Option<PathBuf>,
    /// Sets `LOBSTAH_SERVICE_LABEL`.
    pub label_env: Option<String>,
}

fn inside(root: &Path, p: &Path) -> bool {
    p.starts_with(root) && !p.components().any(|c| c == Component::ParentDir)
}

impl Sandbox {
    /// Run `<binary> doctor [--json]` with no daemon check. `doctor` only reads, so it needs no daemon.
    ///
    /// The run is refused unless the first argument is `doctor`, the only other argument is `--json`, and every path is inside the sandbox.
    pub fn doctor(&self, args: &[&str], opts: &DoctorOpts) -> Result<Output, HarnessError> {
        if args.first() != Some(&"doctor") || args.iter().skip(1).any(|a| *a != "--json") {
            return refuse("doctor runs only as `doctor` with `--json`");
        }
        let root = self.root();
        let path = opts.path.clone().unwrap_or_else(|| self.path_dir());
        if !inside(root, &path) || opts.service_dir.as_deref().is_some_and(|d| !inside(root, d)) {
            return refuse("a doctor path is outside the sandbox root");
        }
        let with_path: Vec<(String, String)> = self
            .env
            .iter()
            .map(|(k, v)| (k.clone(), if k == "PATH" { path.to_string_lossy().into_owned() } else { v.clone() }))
            .collect();
        let real_home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        validate_env(&with_path, root, &real_home, None)?;
        let service = opts.service_dir.iter().map(|d| ("LOBSTAH_SERVICE_DIR", d.to_string_lossy().into_owned()));
        let label = opts.label_env.iter().map(|l| ("LOBSTAH_SERVICE_LABEL", l.clone()));
        let name = unique_name();
        let (out_path, err_path) = (root.join(format!("doctor-{name}.out")), root.join(format!("doctor-{name}.err")));
        let child = Command::new(&self.bin)
            .args(args)
            .env_clear()
            .envs(with_path.iter().map(|(k, v)| (k, v)))
            .envs(service)
            .envs(label)
            .current_dir(root.join("w"))
            .stdin(Stdio::null())
            .stdout(Stdio::from(File::create(&out_path)?))
            .stderr(Stdio::from(File::create(&err_path)?))
            .spawn()?;
        let status = wait_for(child, Duration::from_secs(30))?;
        let read = |p: &Path| fs::read(p).map(|b| String::from_utf8_lossy(&b).into_owned());
        Ok(Output { status, stdout: read(&out_path)?, stderr: read(&err_path)? })
    }
}
