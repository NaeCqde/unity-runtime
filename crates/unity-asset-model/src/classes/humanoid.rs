//! The Mecanim humanoid muscle table: the 95 muscles a humanoid
//! `AnimationClip` drives, in `HumanTrait.MuscleName` order.
//!
//! A muscle curve in a baked clip is a generic binding on the `Animator`
//! (typeID 95, `customType` 8) whose `attribute` is `42 + muscle index`
//! (see [`super::animation_clip::GenericBinding::humanoid_value`]). Each
//! muscle rotates one human bone around one of the three axes of that
//! bone's [`super::avatar::Axes`]: axis 2 is the bone's primary flexion
//! (front-back, down-up, stretch), axis 1 its secondary motion
//! (left-right, in-out, spread) and axis 0 its twist (roll, turn). The
//! muscle value is nominally in `-1..=1` — 0 is the reference pose the
//! avatar's axes were built from, not the T-pose — and scales to the
//! axis' limit angle (see [`super::avatar::Axes::angle`]); real clips
//! regularly exceed the range to force a joint past its limit, so the
//! value is not clamped.

/// One humanoid muscle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Muscle {
    /// The `HumanTrait.MuscleName` name (`Spine Front-Back`, ...).
    pub name: &'static str,
    /// The human bone it rotates, by `HumanTrait.BoneName` name
    /// (`Spine`, `LeftUpperLeg`, `Left Thumb Proximal`, ...): the
    /// `m_HumanName` an [`super::avatar::HumanBone`] carries.
    pub human_name: &'static str,
    /// Which axis of the bone's [`super::avatar::Axes`] it drives:
    /// 0 twist, 1 secondary, 2 primary flexion.
    pub axis: usize,
}

const fn m(name: &'static str, human_name: &'static str, axis: usize) -> Muscle {
    Muscle {
        name,
        human_name,
        axis,
    }
}

/// The number of humanoid muscles (`HumanTrait.MuscleCount`).
pub const MUSCLE_COUNT: usize = 95;

/// Every humanoid muscle, in muscle-index order.
pub const MUSCLES: [Muscle; MUSCLE_COUNT] = [
    // Body (BodyDof): spine, chest, upper chest.
    m("Spine Front-Back", "Spine", 2),
    m("Spine Left-Right", "Spine", 1),
    m("Spine Roll Left-Right", "Spine", 0),
    m("Chest Front-Back", "Chest", 2),
    m("Chest Left-Right", "Chest", 1),
    m("Chest Roll Left-Right", "Chest", 0),
    m("UpperChest Front-Back", "UpperChest", 2),
    m("UpperChest Left-Right", "UpperChest", 1),
    m("UpperChest Roll Left-Right", "UpperChest", 0),
    // Head (HeadDof): neck, head, eyes, jaw.
    m("Neck Nod Down-Up", "Neck", 2),
    m("Neck Tilt Left-Right", "Neck", 1),
    m("Neck Turn Left-Right", "Neck", 0),
    m("Head Nod Down-Up", "Head", 2),
    m("Head Tilt Left-Right", "Head", 1),
    m("Head Turn Left-Right", "Head", 0),
    m("Left Eye Down-Up", "LeftEye", 2),
    m("Left Eye In-Out", "LeftEye", 1),
    m("Right Eye Down-Up", "RightEye", 2),
    m("Right Eye In-Out", "RightEye", 1),
    m("Jaw Close-Open", "Jaw", 2),
    m("Jaw Left-Right", "Jaw", 1),
    // Legs (LegDof), left then right.
    m("Left Upper Leg Front-Back", "LeftUpperLeg", 2),
    m("Left Upper Leg In-Out", "LeftUpperLeg", 1),
    m("Left Upper Leg Roll In-Out", "LeftUpperLeg", 0),
    m("Left Lower Leg Stretch", "LeftLowerLeg", 2),
    m("Left Lower Leg Roll In-Out", "LeftLowerLeg", 0),
    m("Left Foot Up-Down", "LeftFoot", 2),
    m("Left Foot Left-Right", "LeftFoot", 1),
    m("Left Toes Up-Down", "LeftToes", 2),
    m("Right Upper Leg Front-Back", "RightUpperLeg", 2),
    m("Right Upper Leg In-Out", "RightUpperLeg", 1),
    m("Right Upper Leg Roll In-Out", "RightUpperLeg", 0),
    m("Right Lower Leg Stretch", "RightLowerLeg", 2),
    m("Right Lower Leg Roll In-Out", "RightLowerLeg", 0),
    m("Right Foot Up-Down", "RightFoot", 2),
    m("Right Foot Left-Right", "RightFoot", 1),
    m("Right Toes Up-Down", "RightToes", 2),
    // Arms (ArmDof), left then right.
    m("Left Shoulder Down-Up", "LeftShoulder", 2),
    m("Left Shoulder Front-Back", "LeftShoulder", 1),
    m("Left Arm Down-Up", "LeftUpperArm", 2),
    m("Left Arm Front-Back", "LeftUpperArm", 1),
    m("Left Arm Roll In-Out", "LeftUpperArm", 0),
    m("Left Forearm Stretch", "LeftLowerArm", 2),
    m("Left Forearm Roll In-Out", "LeftLowerArm", 0),
    m("Left Hand Down-Up", "LeftHand", 2),
    m("Left Hand In-Out", "LeftHand", 1),
    m("Right Shoulder Down-Up", "RightShoulder", 2),
    m("Right Shoulder Front-Back", "RightShoulder", 1),
    m("Right Arm Down-Up", "RightUpperArm", 2),
    m("Right Arm Front-Back", "RightUpperArm", 1),
    m("Right Arm Roll In-Out", "RightUpperArm", 0),
    m("Right Forearm Stretch", "RightLowerArm", 2),
    m("Right Forearm Roll In-Out", "RightLowerArm", 0),
    m("Right Hand Down-Up", "RightHand", 2),
    m("Right Hand In-Out", "RightHand", 1),
    // Fingers (FingerDof), left hand then right, thumb to little. The
    // proximal joint carries stretch and spread; the other two stretch.
    m("Left Thumb 1 Stretched", "Left Thumb Proximal", 2),
    m("Left Thumb Spread", "Left Thumb Proximal", 1),
    m("Left Thumb 2 Stretched", "Left Thumb Intermediate", 2),
    m("Left Thumb 3 Stretched", "Left Thumb Distal", 2),
    m("Left Index 1 Stretched", "Left Index Proximal", 2),
    m("Left Index Spread", "Left Index Proximal", 1),
    m("Left Index 2 Stretched", "Left Index Intermediate", 2),
    m("Left Index 3 Stretched", "Left Index Distal", 2),
    m("Left Middle 1 Stretched", "Left Middle Proximal", 2),
    m("Left Middle Spread", "Left Middle Proximal", 1),
    m("Left Middle 2 Stretched", "Left Middle Intermediate", 2),
    m("Left Middle 3 Stretched", "Left Middle Distal", 2),
    m("Left Ring 1 Stretched", "Left Ring Proximal", 2),
    m("Left Ring Spread", "Left Ring Proximal", 1),
    m("Left Ring 2 Stretched", "Left Ring Intermediate", 2),
    m("Left Ring 3 Stretched", "Left Ring Distal", 2),
    m("Left Little 1 Stretched", "Left Little Proximal", 2),
    m("Left Little Spread", "Left Little Proximal", 1),
    m("Left Little 2 Stretched", "Left Little Intermediate", 2),
    m("Left Little 3 Stretched", "Left Little Distal", 2),
    m("Right Thumb 1 Stretched", "Right Thumb Proximal", 2),
    m("Right Thumb Spread", "Right Thumb Proximal", 1),
    m("Right Thumb 2 Stretched", "Right Thumb Intermediate", 2),
    m("Right Thumb 3 Stretched", "Right Thumb Distal", 2),
    m("Right Index 1 Stretched", "Right Index Proximal", 2),
    m("Right Index Spread", "Right Index Proximal", 1),
    m("Right Index 2 Stretched", "Right Index Intermediate", 2),
    m("Right Index 3 Stretched", "Right Index Distal", 2),
    m("Right Middle 1 Stretched", "Right Middle Proximal", 2),
    m("Right Middle Spread", "Right Middle Proximal", 1),
    m("Right Middle 2 Stretched", "Right Middle Intermediate", 2),
    m("Right Middle 3 Stretched", "Right Middle Distal", 2),
    m("Right Ring 1 Stretched", "Right Ring Proximal", 2),
    m("Right Ring Spread", "Right Ring Proximal", 1),
    m("Right Ring 2 Stretched", "Right Ring Intermediate", 2),
    m("Right Ring 3 Stretched", "Right Ring Distal", 2),
    m("Right Little 1 Stretched", "Right Little Proximal", 2),
    m("Right Little Spread", "Right Little Proximal", 1),
    m("Right Little 2 Stretched", "Right Little Intermediate", 2),
    m("Right Little 3 Stretched", "Right Little Distal", 2),
];

/// The muscle at `index`, when it is one.
pub fn muscle(index: usize) -> Option<&'static Muscle> {
    MUSCLES.get(index)
}

/// Every muscle that rotates the human bone `human_name`, as
/// `(muscle index, muscle)` pairs in index order.
pub fn muscles_of(human_name: &str) -> impl Iterator<Item = (usize, &'static Muscle)> + '_ {
    MUSCLES
        .iter()
        .enumerate()
        .filter(move |(_, muscle)| muscle.human_name == human_name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_covers_every_muscle_once() {
        assert_eq!(MUSCLES.len(), 95);
        // Names are unique and every axis is one of the three.
        for (i, muscle) in MUSCLES.iter().enumerate() {
            assert!(muscle.axis < 3, "{} axis", muscle.name);
            assert!(
                MUSCLES[..i].iter().all(|other| other.name != muscle.name),
                "duplicate {}",
                muscle.name
            );
        }
        // No bone is driven twice on the same axis.
        for (i, muscle) in MUSCLES.iter().enumerate() {
            assert!(
                MUSCLES[..i].iter().all(|other| {
                    other.human_name != muscle.human_name || other.axis != muscle.axis
                }),
                "{} drives {} axis {} twice",
                muscle.name,
                muscle.human_name,
                muscle.axis
            );
        }
    }

    #[test]
    fn known_indices_land_on_their_bones() {
        // The finger muscles are the last forty: a hand-pose clip drives
        // exactly attributes 97..=136 (42 + 55..=94).
        assert_eq!(muscle(55).unwrap().human_name, "Left Thumb Proximal");
        assert_eq!(muscle(94).unwrap().human_name, "Right Little Distal");
        assert_eq!(muscle(95), None);
        let arm: Vec<_> = muscles_of("LeftUpperArm").collect();
        assert_eq!(
            arm.iter().map(|(i, _)| *i).collect::<Vec<_>>(),
            vec![39, 40, 41]
        );
        assert_eq!(
            arm.iter().map(|(_, m)| m.axis).collect::<Vec<_>>(),
            vec![2, 1, 0]
        );
    }
}
