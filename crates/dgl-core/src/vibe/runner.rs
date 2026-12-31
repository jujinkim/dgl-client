//! Only a verified copy of this client's bundle can serve a channel.
//! The version of another build is data for the install decision, never a path to run.
use super::*;

struct Runner {
    target: &'static str,
    sha256: &'static str,
    size: usize,
    data: &'static [u8],
}

const RUNNERS: &[Runner] = include!(concat!(env!("OUT_DIR"), "/vibe_runners.rs"));

const BUNDLED: &str = env!("DGL_VIBE_RUNNER_VERSION");

/// Runners are versioned yymmdd.build. The first ones carried the app version and sort below.
fn version(text: &str) -> Option<[u32; 2]> {
    let digits = |part: &str| part.bytes().all(|b| b.is_ascii_digit());
    let parts: Vec<_> = text.split('.').collect();
    match parts.as_slice() {
        [day, build] => {
            let valid = day.len() == 6
                && build.len() <= 5
                && [day, build]
                    .iter()
                    .all(|p| digits(p) && !p.starts_with('0'));
            valid.then_some([day.parse().ok()?, build.parse().ok()?])
        }
        [_, _, _, _] => parts
            .iter()
            .zip([2, 2, 2, 5])
            .all(|(p, width)| !p.is_empty() && p.len() <= width && digits(p))
            .then_some([0, 0]),
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VibeRunner {
    #[serde(skip)]
    target: String,
    pub installed_version: String,
    pub bundled_version: String,
    pub update_available: bool,
    /// The app is the outdated side. Only an explicit downgrade may install its copy.
    pub installed_newer: bool,
    pub can_auto_update: bool,
}

impl VibeRunner {
    pub(super) fn offer(target: &str, installed: &Value) -> Self {
        let bundled = version(BUNDLED).expect("valid runner version");
        let text = installed.as_str().unwrap_or("?");
        let found = version(text);
        let update_available = found.is_some_and(|v| v < bundled);
        Self {
            target: target.to_owned(),
            installed_version: if text.is_empty() || found.is_some() {
                text
            } else {
                "?"
            }
            .into(),
            bundled_version: BUNDLED.into(),
            update_available,
            installed_newer: found.is_some_and(|v| v > bundled),
            can_auto_update: update_available,
        }
    }
}

impl Board {
    pub(super) fn receive_with_runner(
        &mut self,
        value: Value,
        request: &Value,
        generation: u64,
        offer: Option<VibeRunner>,
    ) -> Result<()> {
        self.receive(value, request, generation)?;
        if self.runner != offer {
            self.runner = offer;
            self.changed();
        }
        if self.snapshot.installed && self.install_attempted {
            self.install_attempted = false;
            if matches!(self.error.as_str(), "uncertain" | "runner_failed") {
                self.error.clear();
                self.changed();
            }
        }
        Ok(())
    }

    pub(super) fn prepare_install(&self, input: &Value) -> Result<Value> {
        if self.summary || !self.subscribed() {
            return Err(Error::NotReady);
        }
        let offer = self.runner.as_ref().ok_or(Error::NotReady)?;
        let automatic = input["automatic"] == true;
        if automatic && (!offer.update_available || self.install_attempted) {
            return Err(Error::NotReady);
        }
        let mut q = self.snapshot.prepare(input)?;
        // No path, version or target supplied by a UI command is authoritative.
        q["runnerTarget"] = offer.target.clone().into();
        q["expected"] = offer.installed_version.clone().into();
        Ok(q)
    }
}

pub(super) enum Startup {
    Ready(Observer),
    Missing(VibeRunner),
}

pub(super) async fn open(
    transport: &Transport,
    request: &Value,
    current: impl Fn() -> bool,
) -> Result<Startup> {
    let install = request["op"] == "install";
    let action = if install { "vibe-install" } else { "vibe" };
    let mut pipe = Observer::for_action(transport, action).await?;
    let hello = pipe.reply().await?;
    let target = hello["target"].as_str().ok_or(Error::Protocol)?;
    let Some(runner) = RUNNERS.iter().find(|r| r.target == target) else {
        pipe.close().await;
        return Err(Error::LocalToolUnsupported);
    };
    if !current() || (install && request["runnerTarget"] != target) {
        return Err(Error::StaleGeneration);
    }
    let mut reply = pipe
        .exchange(&json!({
            "sha256":runner.sha256, "size":runner.size, "compressed":runner.data.len(),
            "version":BUNDLED, "expected":request["expected"]
        }))
        .await?;
    if reply["upload"] == true {
        if !install {
            return Err(Error::Protocol);
        }
        pipe.upload(runner.data, current).await?;
        reply = pipe.reply().await?;
    }
    match reply["installed"].as_bool() {
        Some(true) => Ok(Startup::Ready(pipe)),
        Some(false) => {
            pipe.close().await;
            Ok(Startup::Missing(VibeRunner::offer(
                target,
                &reply["installedVersion"],
            )))
        }
        _ => Err(Error::Protocol),
    }
}

impl VibeHostOverview {
    pub fn runner_action(&self) -> Option<&'static str> {
        if !self.connected || self.busy || self.installed {
            return None;
        }
        match &self.runner {
            Some(r) if r.installed_newer => Some(t("vibe.runner_downgrade")),
            Some(r) if !r.installed_version.is_empty() => Some(t("vibe.runner_reinstall")),
            None if !self.error.is_empty() => None,
            _ => Some(t("vibe.install")),
        }
    }

    pub fn runner_notice(&self) -> String {
        if self.busy {
            return t("files.loading").into();
        }
        let Some(r) = &self.runner else {
            return if self.error.is_empty() {
                t("vibe.consent").into()
            } else {
                self.error.clone()
            };
        };
        let old = &r.installed_version;
        let new = &r.bundled_version;
        match old.as_str() {
            "" => t("vibe.consent").into(),
            "?" => crate::tr!("vibe.runner_unknown", new),
            _ if r.update_available => crate::tr!("vibe.runner_update", old, new),
            _ if r.installed_newer => crate::tr!("vibe.runner_newer", old, new),
            _ => crate::tr!("vibe.runner_different", old),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runner_versions_are_numeric_bounded_and_never_inferred_from_a_digest() {
        assert!(version("261231.10") > version("261231.9"));
        assert!(version("270101.1") > version("261231.99999"));
        assert_eq!(version("991231.99999"), Some([991231, 99999]));
        // Every runner that carried an app version is older than the first one with its own.
        assert_eq!(version("99.99.99.99999"), Some([0, 0]));
        assert!(version("0.5.3.461") < version("261231.1"));
        for text in [
            "",
            "261231",
            "261231.",
            "261231.0",
            "261231.01",
            "261231.100000",
            "261231.+1",
            "061231.1",
            "26123.1",
            "2612311.1",
            "261231.1.0",
            "1.2.3",
            "100.1.1.1",
            "1.100.1.1",
            "1.1.100.1",
            "1.1.1.100000",
            "v1.2.3.4",
            "1.2.3.4.5",
            "0.0.0.-1",
            "0.0.0.+2",
            "0.0.0.",
        ] {
            assert_eq!(version(text), None, "{text}");
        }
        for (installed, newer, auto) in [
            (json!(""), false, false),
            (Value::Null, false, false),
            (json!("broken"), false, false),
            (json!("0.0.0.1"), false, true),
            (json!(BUNDLED), false, false), // another hash can only be repaired explicitly
            (json!("99.99.99.99999"), false, true),
            (json!("991231.1"), true, false),
        ] {
            let runner = VibeRunner::offer("linux-aarch64", &installed);
            assert_eq!(runner.installed_newer, newer);
            assert_eq!(runner.can_auto_update, auto);
            let wire = serde_json::to_value(&runner).unwrap();
            assert_eq!(wire["updateAvailable"], auto);
            assert_eq!(wire["installedNewer"], newer);
            assert_eq!(wire["bundledVersion"], BUNDLED);
            assert!(wire.get("target").is_none());
            if installed.is_null() || installed == "broken" {
                assert_eq!(wire["installedVersion"], "?");
            }
        }
    }

    #[test]
    fn runner_notice_says_which_side_is_older() {
        for (installed, notice, action) in [
            (
                "0.0.0.1",
                crate::tr!("vibe.runner_update", "0.0.0.1", BUNDLED),
                "vibe.runner_reinstall",
            ),
            (
                "991231.1",
                crate::tr!("vibe.runner_newer", "991231.1", BUNDLED),
                "vibe.runner_downgrade",
            ),
            (
                BUNDLED,
                crate::tr!("vibe.runner_different", BUNDLED),
                "vibe.runner_reinstall",
            ),
        ] {
            let state = VibeHostOverview {
                connected: true,
                runner: Some(VibeRunner::offer("linux-aarch64", &json!(installed))),
                ..Default::default()
            };
            assert_eq!(state.runner_notice(), notice);
            assert_eq!(state.runner_action(), Some(t(action)));
        }
    }

    #[test]
    fn runner_install_requires_a_current_offer_and_failure_allows_only_manual_retry() {
        let client = Client::default();
        let manual = json!({"op":"install","confirmed":true});
        let auto = json!({"op":"install","confirmed":true,"automatic":true,"expected":"x","runnerTarget":"other"});
        let offer = |v| Some(VibeRunner::offer("windows-x86_64", &json!(v)));
        let missing = json!({"installed":false,"runner":{"canAutoUpdate":true}});
        client.overview(0, true);
        let mut b = client.board.lock().unwrap();
        let scope = b.scope();
        b.receive_with_runner(missing.clone(), &scope, 7, offer("0.0.0.1"))
            .unwrap();
        assert!(b.snapshot.runner.is_none());
        assert_eq!(b.prepare(&auto), Err(Error::NotReady));
        b.summary = false;
        for text in ["", "?", "991231.1"] {
            b.runner = offer(text);
            assert_eq!(b.prepare(&auto), Err(Error::NotReady));
            // A newer runner is replaced only by an explicit downgrade from the version shown.
            assert_eq!(b.prepare(&manual).unwrap()["expected"], text);
        }
        b.runner = offer("0.0.0.1");
        assert!(b.prepare(&json!({"op":"install"})).is_err());
        let mut request = b.prepare(&auto).unwrap();
        assert_eq!(request["runnerTarget"], "windows-x86_64");
        assert_eq!(request["expected"], "0.0.0.1");
        request["id"] = "installing".into();
        b.install_attempted = true;
        b.busy = true;
        b.invalidate();
        assert!(b.runner.is_none() && !b.busy);
        let ok = json!({"installed":true, "requestId":"installing"});
        assert_eq!(
            b.receive_with_runner(ok.clone(), &request, 7, None),
            Err(Error::StaleGeneration)
        );
        b.receive_with_runner(missing, &scope, 8, offer("0.0.0.1"))
            .unwrap();
        assert_eq!(b.prepare(&auto), Err(Error::NotReady));
        assert!(b.prepare(&manual).is_ok());
        drop(b);
        let retry = client.overview(0, false).unwrap();
        assert!(!retry.runner.as_ref().unwrap().can_auto_update);
        assert_eq!(retry.runner_action(), Some(t("vibe.runner_reinstall")));
        let mut b = client.board.lock().unwrap();
        assert_eq!(
            b.receive_with_runner(ok, &request, 7, None),
            Err(Error::StaleGeneration)
        );
        let mut retry = b.prepare(&manual).unwrap();
        retry["id"] = "retry".into();
        b.receive_with_runner(
            json!({"installed":true,"requestId":"retry"}),
            &retry,
            8,
            None,
        )
        .unwrap();
        assert_eq!(b.snapshot.ack, "retry");
        assert!(b.snapshot.installed && !b.install_attempted && b.runner.is_none());
        assert!(b.prepare(&manual).is_err());
    }

    #[test]
    fn runner_auto_update_is_a_device_preference_that_defaults_off() {
        use crate::model::Preferences;
        let mut prefs: Preferences = serde_json::from_value(json!({"vibeAuto":["lab"]})).unwrap();
        assert!(!prefs.vibe_runner_auto_update);
        assert!(
            serde_json::to_value(&prefs)
                .unwrap()
                .get("vibeRunnerAutoUpdate")
                .is_none()
        );
        prefs.vibe_runner_auto_update = true;
        let saved = serde_json::to_value(&prefs).unwrap();
        assert_eq!(saved["vibeRunnerAutoUpdate"], true);
        assert_eq!(serde_json::from_value::<Preferences>(saved).unwrap(), prefs);
    }
}
