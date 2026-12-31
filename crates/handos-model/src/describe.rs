//! Triggers in words, for `handos inspect` and the HUD: `pinch(right, index):hold(0.3)`.

use std::fmt;

use handos_hands::{Role, features::Finger};

use crate::{
    Point, Trigger,
    signal::PointNode,
    trigger::{HandSel, Node, Primitive, Region, Resource},
};

impl HandSel {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::Any => "any",
        }
    }
}

const fn role_name(role: Role) -> &'static str {
    match role {
        Role::Left => "left",
        Role::Right => "right",
    }
}

/// `index.tip`; the names are those of `h.hand`.
fn joint_name(joint: usize) -> String {
    const PARTS: [&str; 4] = ["mcp", "pip", "dip", "tip"];
    const THUMB: [&str; 4] = ["cmc", "mcp", "ip", "tip"];
    match joint {
        0 => "wrist".to_owned(),
        1..=4 => format!("thumb.{}", THUMB[joint - 1]),
        _ => {
            let finger = Finger::ALL[((joint - 1) / 4).min(4)];
            format!("{}.{}", finger.name(), PARTS[(joint - 1) % 4])
        }
    }
}

fn point(at: &Point) -> String {
    match at.node() {
        PointNode::Fixed([x, y]) => format!("{x:.0} {y:.0}"),
        PointNode::Joint(role, joint) => format!("{}.{}", role_name(*role), joint_name(*joint)),
        PointNode::Align(role, joint) => {
            format!("{}.align.{}", role_name(*role), joint_name(*joint))
        }
        PointNode::Palm(role) => format!("{}.palm", role_name(*role)),
        PointNode::Aim(role) => format!("{}.aim", role_name(*role)),
        PointNode::Pinch(role, finger) => format!("{}.pinch.{}", role_name(*role), finger.name()),
        PointNode::Output { .. } => "output".to_owned(),
        PointNode::Pointer => "pointer".to_owned(),
        PointNode::Item(id) => format!("item {}", id.0),
        PointNode::Lerp(a, b, _) => format!("{}~{}", point(a), point(b)),
        PointNode::Offset(of, _) | PointNode::Smooth { of, .. } => point(of),
    }
}

fn fingers(set: &[bool; 5]) -> String {
    let named: Vec<_> = Finger::ALL
        .iter()
        .zip(set)
        .filter(|(_, on)| **on)
        .map(|(finger, _)| finger.name())
        .collect();
    named.join("+")
}

/// As scripts write them in `:claims(…)`.
impl fmt::Display for Resource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let side = |role: &Role| if *role == Role::Left { "left" } else { "right" };
        match self {
            Self::Hand(role) => write!(f, "hand:{}", side(role)),
            Self::Pinch(role, finger) => write!(f, "pinch:{}:{}", side(role), finger.name()),
            Self::Pointer => f.write_str("pointer"),
            Self::Keyboard => f.write_str("keyboard"),
        }
    }
}

impl fmt::Display for Primitive {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Pinch { hand, finger } => {
                write!(f, "pinch({}, {})", hand.name(), finger.name())
            }
            Self::Near { a, b, .. } => write!(f, "near({}, {})", point(a), point(b)),
            Self::Pose { hand, is } => write!(f, "pose({}, {})", hand.name(), is.name()),
            Self::Facing { hand, palm } => {
                let side = if *palm { "palm" } else { "back" };
                write!(f, "facing({}, {side})", hand.name())
            }
            Self::Extended {
                hand, fingers: set, ..
            } => write!(f, "extended({}, {})", hand.name(), fingers(set)),
            Self::Shake { hand, .. } => write!(f, "shake({})", hand.name()),
            Self::Swipe { hand, direction } => match direction {
                Some(direction) => write!(f, "swipe({}, {})", hand.name(), direction.name()),
                None => write!(f, "swipe({})", hand.name()),
            },
            Self::Cross {
                hand, fingers: set, ..
            } => write!(f, "cross({}, {})", hand.name(), fingers(set)),
            Self::Inside { point: at, region } => {
                let region = match region {
                    Region::Rect(_) => "rectangle".to_owned(),
                    Region::Circle { .. } => "circle".to_owned(),
                    Region::Polygon(_) => "stroke".to_owned(),
                    Region::Item(id) => format!("item {}", id.0),
                };
                write!(f, "inside({}, {region})", point(at))
            }
            Self::Present { hand } => write!(f, "present({})", hand.name()),
            Self::Custom { name, .. } => write!(f, "custom({name})"),
        }
    }
}

impl fmt::Display for Trigger {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let list = |f: &mut fmt::Formatter<'_>, name: &str, parts: &[Self]| {
            write!(f, "{name}{{")?;
            for (i, part) in parts.iter().enumerate() {
                let comma = if i == 0 { "" } else { ", " };
                write!(f, "{comma}{part}")?;
            }
            f.write_str("}")
        };
        match &*self.node {
            Node::Prim { primitive, .. } => write!(f, "{primitive}")?,
            Node::All(parts) => list(f, "all", parts)?,
            Node::Any(parts) => list(f, "any", parts)?,
            Node::None(parts) => list(f, "none", parts)?,
            Node::Seq { first, then, .. } => write!(f, "seq{{{first}, {then}}}")?,
        }
        if let Some(hold) = self.hold {
            write!(f, ":hold({})", hold.seconds)?;
        }
        if self.tap.is_some() {
            f.write_str(":tap()")?;
        }
        if self.double_tap.is_some() {
            f.write_str(":double_tap()")?;
        }
        if let Some(seconds) = self.cooldown {
            write!(f, ":cooldown({seconds})")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use handos_hands::features::Pose;

    use super::*;

    #[test]
    fn a_trigger_reads_like_the_script_that_made_it() {
        let pinch = Trigger::pinch(Role::Right, Finger::Index);
        assert_eq!(
            pinch.clone().with_hold(0.3).to_string(),
            "pinch(right, index):hold(0.3)"
        );
        assert_eq!(
            pinch.clone().with_tap(0.3).to_string(),
            "pinch(right, index):tap()"
        );
        let near = Trigger::primitive(Primitive::Near {
            a: Point::new(PointNode::Joint(Role::Left, 8)),
            b: Point::new(PointNode::Palm(Role::Right)),
            within: 0.35,
        });
        let fist = Trigger::primitive(Primitive::Pose {
            hand: HandSel::Any,
            is: Pose::Fist,
        });
        let both = Trigger::new(Node::All(vec![near, Trigger::new(Node::None(vec![fist]))]));
        assert_eq!(
            both.to_string(),
            "all{near(left.index.tip, right.palm), none{pose(any, fist)}}"
        );
    }

    #[test]
    fn every_joint_has_the_name_scripts_use() {
        let names: Vec<_> = [0, 1, 2, 3, 4, 5, 8, 9, 17, 20].map(joint_name).to_vec();
        assert_eq!(
            names,
            [
                "wrist",
                "thumb.cmc",
                "thumb.mcp",
                "thumb.ip",
                "thumb.tip",
                "index.mcp",
                "index.tip",
                "middle.mcp",
                "pinky.mcp",
                "pinky.tip"
            ]
        );
    }
}
