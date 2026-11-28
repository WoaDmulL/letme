use crate::proto::ei::Interface;
use crate::proto::ei::device::Region;
use crate::proto::ei::input::Modifiers;
use crate::proto::xkb::CompiledKeymap;

#[derive(Debug)]
pub(super) struct Device {
    pub(super) id: u64,
    pub(super) version: u32,
    /// Each sub-interface the device has, and its object.
    pub(super) interfaces: Vec<(Interface, u64)>,
    pub(super) regions: Vec<Region>,
    pub(super) layout: Layout,
    pub(super) modifiers: Modifiers,
    /// The EIS server has described the device completely.
    pub(super) done: bool,
    pub(super) resumed: bool,
    pub(super) emulating: bool,
}

/// The keymap of a device's keyboard.
#[derive(Debug)]
pub(super) enum Layout {
    /// The EIS server sent none, so it reads keys by a layout `letme` cannot know.
    Missing,
    Compiled(CompiledKeymap),
    /// A keymap of another type, or text `letme` cannot read.
    Unreadable,
}

impl Device {
    pub(super) fn new(id: u64, version: u32) -> Self {
        Self {
            id,
            version,
            interfaces: Vec::new(),
            regions: Vec::new(),
            layout: Layout::Missing,
            modifiers: Modifiers::default(),
            done: false,
            resumed: false,
            emulating: false,
        }
    }

    pub(super) fn object(&self, interface: Interface) -> Option<u64> {
        self.interfaces
            .iter()
            .find(|&&(known, _)| known == interface)
            .map(|&(_, object)| object)
    }

    pub(super) fn has(&self, interface: Interface) -> bool {
        self.object(interface).is_some()
    }

    /// Whether an absolute position lands on the device: libei drops one outside every region.
    pub(super) fn reaches(&self, x: i32, y: i32) -> bool {
        self.has(Interface::PointerAbsolute)
            && self.regions.iter().any(|region| region.contains(x, y))
    }
}

/// The sub-interfaces of a pointer device.
pub(super) const POINTER: [Interface; 4] = [
    Interface::Pointer,
    Interface::PointerAbsolute,
    Interface::Button,
    Interface::Scroll,
];

/// The sub-interfaces whose devices `letme` binds a seat for.
pub(super) const INPUT: [Interface; 6] = [
    Interface::Pointer,
    Interface::PointerAbsolute,
    Interface::Scroll,
    Interface::Button,
    Interface::Keyboard,
    Interface::Text,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_absolute_position_must_land_in_a_region_of_an_absolute_pointer() {
        let mut device = Device::new(1, 3);
        device.regions.push(Region {
            x: 0,
            y: 0,
            width: 100,
            height: 100,
        });
        assert!(!device.reaches(10, 10));
        device.interfaces.push((Interface::PointerAbsolute, 2));
        assert!(device.reaches(10, 10));
        assert!(!device.reaches(100, 10));
    }
}
