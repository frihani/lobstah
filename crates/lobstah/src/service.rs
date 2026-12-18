//! Service definition text for systemd (Linux) and launchd (macOS).
//!
//! Both functions only build text. They compile and test on every OS. Nothing is installed here.

/// The values a service definition needs.
#[derive(Clone, Copy, Debug)]
pub struct ServiceSpec<'a> {
    /// The launchd label. Not used by systemd, where the file name is the unit name.
    pub label: &'a str,
    /// Absolute path of the `lobstah` binary.
    pub exe: &'a str,
    /// The `PATH` value the daemon runs with.
    pub path: &'a str,
    /// Directory for the daemon log. Both managers write `daemon.log` there.
    pub log_dir: &'a str,
    /// Extra environment variables, in order. The names are fixed by the caller.
    pub env: &'a [(&'a str, &'a str)],
}

/// Builds a systemd user unit that runs `lobstah daemon`.
///
/// `KillMode=process` keeps tmux and Claude alive when the daemon stops.
pub fn systemd_unit(spec: &ServiceSpec<'_>) -> String {
    let lines: Vec<String> = spec
        .env
        .iter()
        .map(|(k, v)| format!("Environment=\"{k}={}\"\n", systemd_escape(v, Setting::Environment)))
        .collect();
    let extra = lines.concat();
    let log = format!("append:{}/daemon.log", spec.log_dir.replace('%', "%%"));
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
         {extra}\
         StandardOutput={log}\n\
         StandardError={log}\n\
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
///
/// `AbandonProcessGroup` keeps tmux and Claude alive when the job stops.
pub fn launchd_plist(spec: &ServiceSpec<'_>) -> String {
    let lines: Vec<String> = spec
        .env
        .iter()
        .map(|(k, v)| format!("\x20   <key>{}</key>\n\x20   <string>{}</string>\n", xml_escape(k), xml_escape(v)))
        .collect();
    let extra = lines.concat();
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n\
         <dict>\n\
         \x20 <key>Label</key>\n\
         \x20 <string>{label}</string>\n\
         \x20 <key>ProgramArguments</key>\n\
         \x20 <array>\n\
         \x20   <string>{exe}</string>\n\
         \x20   <string>daemon</string>\n\
         \x20 </array>\n\
         \x20 <key>EnvironmentVariables</key>\n\
         \x20 <dict>\n\
         \x20   <key>PATH</key>\n\
         \x20   <string>{path}</string>\n\
         {extra}\
         \x20 </dict>\n\
         \x20 <key>RunAtLoad</key>\n\
         \x20 <true/>\n\
         \x20 <key>KeepAlive</key>\n\
         \x20 <dict><key>SuccessfulExit</key><false/></dict>\n\
         \x20 <key>AbandonProcessGroup</key>\n\
         \x20 <true/>\n\
         \x20 <key>StandardOutPath</key>\n\
         \x20 <string>{log_dir}/daemon.log</string>\n\
         \x20 <key>StandardErrorPath</key>\n\
         \x20 <string>{log_dir}/daemon.log</string>\n\
         </dict>\n\
         </plist>\n",
        label = xml_escape(spec.label),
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

    const SPEC: ServiceSpec<'static> = ServiceSpec {
        label: "com.lobstah.daemon",
        exe: "/opt/lobstah",
        path: "/usr/bin:/bin",
        log_dir: "/logs",
        env: &[],
    };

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

    #[test]
    fn systemd_unit_logs_and_keeps_children() {
        let text = systemd_unit(&SPEC);
        assert!(text.contains("StandardOutput=append:/logs/daemon.log\n"));
        assert!(text.contains("StandardError=append:/logs/daemon.log\n"));
        assert!(text.contains("Restart=on-failure\n"));
        assert!(!text.contains("AbandonProcessGroup"));
    }

    #[test]
    fn systemd_unit_adds_passthrough_variables_in_order() {
        let env = [("LOBSTAH_STATE_DIR", "/s 1/%x"), ("LOBSTAH_TMUX_SOCKET", "sock")];
        let text = systemd_unit(&ServiceSpec { env: &env, ..SPEC });
        let state = text.find("Environment=\"LOBSTAH_STATE_DIR=/s 1/%%x\"\n").unwrap();
        let socket = text.find("Environment=\"LOBSTAH_TMUX_SOCKET=sock\"\n").unwrap();
        assert!(state < socket);
    }

    #[test]
    fn systemd_unit_has_no_passthrough_line_when_none_is_set() {
        let text = systemd_unit(&SPEC);
        assert_eq!(text.matches("Environment=").count(), 1);
    }

    #[test]
    fn launchd_plist_abandons_the_process_group_and_keeps_alive() {
        let text = launchd_plist(&SPEC);
        assert!(text.contains("<key>AbandonProcessGroup</key>\n  <true/>\n"));
        assert!(text.contains("<key>KeepAlive</key>"));
        assert!(text.contains("<string>daemon</string>"));
        assert!(text.contains("<string>/usr/bin:/bin</string>"));
        assert!(text.contains("<key>StandardErrorPath</key>\n  <string>/logs/daemon.log</string>"));
    }

    #[test]
    fn launchd_plist_uses_the_label_and_adds_passthrough_variables() {
        let env = [("LOBSTAH_STATE_DIR", "/s&1")];
        let text = launchd_plist(&ServiceSpec { label: "com.x.y", env: &env, ..SPEC });
        assert!(text.contains("<key>Label</key>\n  <string>com.x.y</string>"));
        assert!(!text.contains("com.lobstah.daemon"));
        assert!(text.contains("<key>LOBSTAH_STATE_DIR</key>\n    <string>/s&amp;1</string>"));
        assert!(!launchd_plist(&SPEC).contains("LOBSTAH_STATE_DIR"));
    }
}
