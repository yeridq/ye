use serde::Deserialize;
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, Deserialize)]
#[serde(try_from = "u8")]
pub(crate) struct Slot(u8);

impl TryFrom<u8> for Slot {
    type Error = &'static str;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        (value < 64)
            .then_some(Self(value))
            .ok_or("expected a slot from 0 to 63")
    }
}

#[derive(Default)]
pub(crate) struct Replies(Vec<Option<[u8; 32]>>);

impl Replies {
    pub(crate) fn unchanged(&mut self, slot: Slot, request: &[u8], response: &[u8]) -> bool {
        let request = request.trim_ascii();
        let digest = Sha256::new()
            .chain_update((request.len() as u64).to_le_bytes())
            .chain_update(request)
            .chain_update(response)
            .finalize()
            .into();
        if self.0.is_empty() {
            self.0.resize(64, None);
        }
        self.0[usize::from(slot.0)].replace(digest) == Some(digest)
    }

    pub(crate) fn clear(&mut self) {
        self.0.clear();
    }
}
