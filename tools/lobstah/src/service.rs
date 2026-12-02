//! Service definition text for systemd (Linux) and launchd (macOS).
//!
//! Both functions only build text. They compile and test on every OS. Nothing is installed here.

/// The values a service definition needs.
#[derive(Clone, Copy, Debug)]
pub struct ServiceSpec<'a> {
    /// Absolute path of the `lobstah` binary.
    pub exe: &'a str,
    /// The `PATH` value the daemon runs with.
    pub path: &'a str,
    /// Directory for the daemon log (launchd only; systemd uses the journal).
    pub log_dir: &'a str,
}

/// Builds a systemd user unit that runs `lobstah daemon`.
///
/// `KillMode=process` keeps tmux and Claude alive when the daemon stops.
pub fn systemd_unit(spec: &ServiceSpec<'_>) -> String {
    format!(
        "[Unit]\n\
         Description=Lobstah daemon\n\
         After=default.target\n\
         \n\
         [Service]\n\
         Type=simple\n\
         ExecStart=\"{exe}\" daemon\n\
         Restart=on-failure\n\
         RestartSec=5\n\
         Environment=\"PATH={path}\"\n\
         KillMode=process\n\
         TimeoutStopSec=15\n\
         \n\
         [Install]\n\
         WantedBy=default.target\n",
        exe = systemd_escape(spec.exe, Setting::ExecStart),
        path = systemd_escape(spec.path, Setting::Environment),
    )
}

/// Builds a launchd property list that runs `lobstah daemon` at load.
pub fn launchd_plist(spec: &ServiceSpec<'_>) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <plist version=\"1.0\">\n\
         <dict>\n\
         \x20 <key>Label</key>\n\
         \x20 <string>com.lobstah.daemon</string>\n\
         \x20 <key>ProgramArguments</key>\n\
         \x20 <array>\n\
         \x20   <string>{exe}</string>\n\
         \x20   <string>daemon</string>\n\
         \x20 </array>\n\
         \x20 <key>EnvironmentVariables</key>\n\
         \x20 <dict>\n\
         \x20   <key>PATH</key>\n\
         \x20   <string>{path}</string>\n\
         \x20 </dict>\n\
         \x20 <key>RunAtLoad</key>\n\
         \x20 <true/>\n\
         \x20 <key>KeepAlive</key>\n\
         \x20 <dict><key>SuccessfulExit</key><false/></dict>\n\
         \x20 <key>StandardOutPath</key>\n\
         \x20 <string>{log_dir}/daemon.log</string>\n\
         \x20 <key>StandardErrorPath</key>\n\
         \x20 <string>{log_dir}/daemon.log</string>\n\
         </dict>\n\
         </plist>\n",
        exe = xml_escape(spec.exe),
        path = xml_escape(spec.path),
        log_dir = xml_escape(spec.log_dir),
    )
}

/// The systemd setting that receives an escaped value.
#[derive(Clone, Copy)]
enum Setting {
    /// Expands `%` specifiers and `$` variables.
    ExecStart,
    /// Expands `%` specifiers only.
    Environment,
}

/// Escapes text for a double-quoted systemd value: backslash, quote, `%`, and `$` in `ExecStart=`.
fn systemd_escape(text: &str, setting: Setting) -> String {
    let quoted = text.replace('\\', "\\\\").replace('"', "\\\"").replace('%', "%%");
    match setting {
        Setting::ExecStart => quoted.replace('$', "$$"),
        Setting::Environment => quoted,
    }
}

/// Escapes text for an XML element body.
fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPEC: ServiceSpec<'static> = ServiceSpec { exe: "/opt/lobstah", path: "/usr/bin:/bin", log_dir: "/logs" };

    #[test]
    fn systemd_unit_has_the_key_lines() {
        let text = systemd_unit(&SPEC);
        assert!(text.contains("ExecStart=\"/opt/lobstah\" daemon\n"));
        assert!(text.contains("Environment=\"PATH=/usr/bin:/bin\"\n"));
        assert!(text.contains("KillMode=process\n"));
        assert!(text.contains("WantedBy=default.target\n"));
    }

    #[test]
    fn systemd_unit_escapes_special_characters() {
        let spec = ServiceSpec { exe: "/opt/my \"app\"/100%", ..SPEC };
        let text = systemd_unit(&spec);
        assert!(text.contains("ExecStart=\"/opt/my \\\"app\\\"/100%%\" daemon\n"));
    }

    #[test]
    fn systemd_unit_doubles_the_dollar_sign_in_exec_start_only() {
        let spec = ServiceSpec { exe: "/opt/$HOME/bin", path: "/a/$b", ..SPEC };
        let text = systemd_unit(&spec);
        assert!(text.contains("ExecStart=\"/opt/$$HOME/bin\" daemon\n"));
        assert!(text.contains("Environment=\"PATH=/a/$b\"\n"));
    }

    #[test]
    fn systemd_unit_doubles_percent_in_both_settings() {
        let spec = ServiceSpec { exe: "/opt/50%/bin", path: "/a/%h", ..SPEC };
        let text = systemd_unit(&spec);
        assert!(text.contains("ExecStart=\"/opt/50%%/bin\" daemon\n"));
        assert!(text.contains("Environment=\"PATH=/a/%%h\"\n"));
    }

    #[test]
    fn launchd_plist_has_the_key_entries() {
        let text = launchd_plist(&SPEC);
        assert!(text.contains("<string>com.lobstah.daemon</string>"));
        assert!(text.contains("<string>/opt/lobstah</string>"));
        assert!(text.contains("<string>/logs/daemon.log</string>"));
        assert!(text.contains("<key>RunAtLoad</key>"));
        assert!(text.starts_with("<?xml"));
        assert!(text.ends_with("</plist>\n"));
    }

    #[test]
    fn launchd_plist_escapes_xml() {
        let spec = ServiceSpec { exe: "/opt/a&b<c>", ..SPEC };
        let text = launchd_plist(&spec);
        assert!(text.contains("<string>/opt/a&amp;b&lt;c&gt;</string>"));
    }
}
