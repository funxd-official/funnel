use serde::{Deserialize, Serialize};
use std::fmt;
use uuid::Uuid;

macro_rules! define_id {
    ($name:ident) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(Uuid);

        impl $name {
            pub fn new() -> Self {
                Self(Uuid::now_v7())
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(f)
            }
        }
    };
}

define_id!(CollectionId);
define_id!(FolderId);
define_id!(RequestId);
define_id!(EnvironmentId);
define_id!(HistoryId);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_ids_are_v7_and_old_v4_ids_still_load() {
        let id = RequestId::new();
        assert_eq!(id.0.get_version_num(), 7);
        let old: RequestId = serde_json::from_str("\"0b6f3a52-6a1e-4c2b-9f3e-2d4c5b6a7e81\"").unwrap();
        assert_eq!(old.0.get_version_num(), 4);
    }
}
