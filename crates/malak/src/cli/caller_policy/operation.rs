//! Explicit command policy entries. Adding an entry requires its effect.
use super::Effect;

macro_rules! operations {
    ($($variant:ident => ($name:literal, $effect:ident)),+ $(,)?) => {
        #[derive(Clone, Copy)]
        pub(in crate::cli) enum Operation { $($variant),+ }

        impl Operation {
            pub(in crate::cli) fn policy(self) -> (&'static str, Effect) {
                match self { $(Self::$variant => ($name, Effect::$effect)),+ }
            }

            #[cfg(test)]
            const ALL: &[Self] = &[$(Self::$variant),+];
        }
    };
}

operations! {
    BoardStart => ("board start", Changes),
    BoardStop => ("board stop", Changes),
    BoardStatus => ("board status", ReadOnly),
    Rekey => ("rekey", Changes),
    Release => ("release", Changes),
    Revoke => ("revoke", Changes),
    ChannelCreate => ("channel create", Changes),
    ChannelRemove => ("channel remove", Changes),
    Trim => ("trim", Changes),
    Tail => ("tail", ReadOnly),
    Grant => ("grant", Changes),
    Recover => ("recover", Changes),
    CreateBoard => ("create board", Changes),
    OwnerOrder => ("owner order", Changes),
    OwnerPeer => ("owner peer note", Changes),
    OwnerOrderSeat => ("owner order seat", Changes),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_owner_command_has_one_declared_effect() {
        let mut names = std::collections::BTreeSet::new();
        let mut reads = Vec::new();
        for operation in Operation::ALL {
            let (name, effect) = operation.policy();
            assert!(names.insert(name), "duplicate owner policy: {name}");
            match effect {
                Effect::ReadOnly => reads.push(name),
                Effect::Changes => {}
            }
        }
        assert_eq!(reads, ["board status", "tail"]);
    }
}
