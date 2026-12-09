//! The XDG Settings portal exposes the system accent on both Wayland and X11.
use ashpd::desktop::{Color, settings::Settings};
use futures_lite::StreamExt;
use std::{pin::pin, time::Duration};
use tokio::{runtime::Runtime, sync::watch, task::JoinHandle};

pub(super) struct Appearance {
    color: watch::Receiver<Option<u32>>,
    watcher: JoinHandle<()>,
}

impl Appearance {
    pub(super) fn new(runtime: &Runtime) -> Self {
        let (sender, color) = watch::channel(None);
        let watcher = runtime.spawn(async move {
            loop {
                watch_portal(&sender).await;
                tokio::time::sleep(Duration::from_secs(30)).await;
            }
        });
        Self { color, watcher }
    }

    pub(super) fn dirty(&self) -> bool {
        self.color.has_changed().unwrap_or(false)
    }

    pub(super) fn accent(&mut self) -> Option<u32> {
        *self.color.borrow_and_update()
    }
}

impl Drop for Appearance {
    fn drop(&mut self) {
        self.watcher.abort();
    }
}

async fn watch_portal(sender: &watch::Sender<Option<u32>>) {
    let Ok(portal) = Settings::new().await else {
        sender.send_replace(None);
        return;
    };
    // Subscribe before the first read so a concurrent settings change is observed.
    let owners = portal.receive_owner_changed().await;
    let changes = portal.receive_accent_color_changed().await;
    let read = async || portal.accent_color().await.ok().and_then(rgb);
    sender.send_replace(read().await);
    let (Ok(mut owners), Ok(changes)) = (owners, changes) else {
        return;
    };
    let mut changes = pin!(changes);
    loop {
        // A signal queued before the initial read or a portal restart can carry an old color.
        let available = tokio::select! {
            change = changes.next() => change.map(|_| true),
            owner = owners.next() => owner.map(|name| name.is_some()),
        };
        let color = match available {
            Some(true) => read().await,
            Some(false) => None,
            None => break,
        };
        sender.send_replace(color);
    }
    sender.send_replace(None);
}

fn rgb(color: Color) -> Option<u32> {
    let channels = [color.red(), color.green(), color.blue()];
    // The portal specifies out-of-range components as an unset accent.
    if !channels.iter().all(|c| (0.0..=1.0).contains(c)) {
        return None;
    }
    let [r, g, b] = channels.map(|c| (c * 255.).round() as u8);
    Some(u32::from_be_bytes([0, r, g, b]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portal_srgb_includes_black_and_white_and_rejects_unset_colors() {
        assert_eq!(rgb(Color::new(0., 0., 0.)), Some(0));
        assert_eq!(rgb(Color::new(1., 1., 1.)), Some(0xffffff));
        assert_eq!(rgb(Color::new(1., 0.5, 0.25)), Some(0xff8040));
        assert_eq!(rgb(Color::new(-1., -1., -1.)), None);
        assert_eq!(rgb(Color::new(0., 1.1, 0.)), None);
        assert_eq!(rgb(Color::new(0., 0., f64::NAN)), None);
    }
}
