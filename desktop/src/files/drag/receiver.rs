//! The native target can run in the middle of an OLE callback. Only access
//! published panel geometry and a queue here, never a GPUI view.
use super::{Bounds, FileId, PathBuf, Pixels, point, px};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

pub(super) struct Region {
    pub id: FileId,
    pub folder: String,
    pub bounds: Rc<Cell<Bounds<Pixels>>>,
}
#[derive(Default)]
pub(super) struct Receiver {
    pub scale: Cell<f32>,
    pub regions: RefCell<Vec<Region>>,
    pub exporting: Cell<bool>,
    pub drops: RefCell<Vec<(FileId, String, Vec<PathBuf>)>>,
}

impl Receiver {
    pub fn destination(&self, x: i32, y: i32) -> Option<(FileId, String)> {
        if self.exporting.get() {
            return None;
        }
        let scale = self.scale.get();
        let p = point(px(x as f32 / scale), px(y as f32 / scale));
        self.regions
            .try_borrow()
            .ok()?
            .iter()
            .find(|r| r.bounds.get().contains(&p))
            .map(|r| (r.id, r.folder.clone()))
    }
}

#[test]
fn split_panels_use_scaled_coordinates_and_reject_our_own_drag() {
    use gpui::size;
    let receiver = Receiver::default();
    receiver.scale.set(1.5);
    for (id, x, folder) in [(1, 10., "/a"), (2, 210., "/b")] {
        receiver.regions.borrow_mut().push(Region {
            id,
            folder: folder.into(),
            bounds: Rc::new(Cell::new(Bounds::new(
                point(px(x), px(20.)),
                size(px(200.), px(100.)),
            ))),
        });
    }
    assert!(receiver.destination(0, 35).is_none());
    assert_eq!(receiver.destination(300, 35), Some((1, "/a".into())));
    let target = receiver.destination(330, 35).unwrap();
    assert_eq!(target, (2, "/b".into()));
    receiver
        .drops
        .borrow_mut()
        .push((target.0, target.1, vec!["file.txt".into()]));
    receiver.regions.borrow_mut()[1].folder = "/other".into();
    assert_eq!(receiver.drops.take()[0].1, "/b");
    receiver.exporting.set(true);
    assert!(receiver.destination(330, 35).is_none());
    receiver.exporting.set(false);
    receiver.regions.borrow_mut().clear();
    assert!(receiver.destination(330, 35).is_none());
}
