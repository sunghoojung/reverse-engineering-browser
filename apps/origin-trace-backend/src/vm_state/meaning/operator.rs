//! What a handler can do with two values.

/// Those met most stand before the others of their kind.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Operator {
    Add,
    Subtract,
    Multiply32,
    Multiply,
    Divide,
    Xor,
    And,
    Or,
    Left,
    Right,
    RightSigned,
    Rest,
    Less,
    AtMost,
    Equal,
    Unequal,
    /// `a[b]`
    Member,
}

pub const OPERATORS: [Operator; 16] = [
    Operator::Add,
    Operator::Subtract,
    Operator::Multiply32,
    Operator::Multiply,
    Operator::Divide,
    Operator::Xor,
    Operator::And,
    Operator::Or,
    Operator::Left,
    Operator::Right,
    Operator::RightSigned,
    Operator::Rest,
    Operator::Less,
    Operator::AtMost,
    Operator::Equal,
    Operator::Unequal,
];

pub const COMPARISONS: [Operator; 4] = [
    Operator::Less,
    Operator::AtMost,
    Operator::Equal,
    Operator::Unequal,
];

/// A number as JavaScript's operators on bits take it.
pub fn int(number: f64) -> i32 {
    if number.abs() < 2_147_483_648.0 {
        return number as i32;
    }
    if !number.is_finite() {
        return 0;
    }
    number.trunc().rem_euclid(4_294_967_296.0) as u32 as i32
}

impl Operator {
    pub fn word(self) -> &'static str {
        match self {
            Self::Add => "+",
            Self::Subtract => "-",
            Self::Multiply32 | Self::Multiply => "*",
            Self::Divide => "/",
            Self::Xor => "^",
            Self::And => "&",
            Self::Or => "|",
            Self::Left => "<<",
            Self::Right => ">>>",
            Self::RightSigned => ">>",
            Self::Rest => "%",
            Self::Less => "<",
            Self::AtMost => "<=",
            Self::Equal => "===",
            Self::Unequal => "!==",
            Self::Member => "[]",
        }
    }

    pub fn swaps(self) -> bool {
        use Operator::*;
        matches!(
            self,
            Add | Multiply32 | Multiply | Xor | And | Or | Equal | Unequal
        )
    }

    /// Whether it says yes or no.
    pub fn compares(self) -> bool {
        COMPARISONS.contains(&self)
    }

    pub fn of(self, a: f64, b: f64) -> f64 {
        let truth = |yes: bool| f64::from(u8::from(yes));
        match self {
            Self::Add => a + b,
            Self::Subtract => a - b,
            Self::Multiply32 => f64::from(int(a).wrapping_mul(int(b))),
            Self::Multiply => a * b,
            Self::Divide => a / b,
            Self::Xor => f64::from(int(a) ^ int(b)),
            Self::And => f64::from(int(a) & int(b)),
            Self::Or => f64::from(int(a) | int(b)),
            Self::Left => f64::from(int(a).wrapping_shl(int(b) as u32)),
            Self::Right => f64::from((int(a) as u32).wrapping_shr(int(b) as u32)),
            Self::RightSigned => f64::from(int(a).wrapping_shr(int(b) as u32)),
            Self::Rest => a % b,
            Self::Less => truth(a < b),
            Self::AtMost => truth(a <= b),
            Self::Equal => truth(a == b),
            Self::Unequal => truth(a != b),
            Self::Member => f64::NAN,
        }
    }

    /// The same on whole numbers, as compiled code has it.
    pub fn of_whole(self, a: i64, b: i64) -> Option<i64> {
        let bits = b as u32;
        Some(match self {
            Self::Add => a.wrapping_add(b),
            Self::Subtract => a.wrapping_sub(b),
            Self::Multiply32 | Self::Multiply => a.wrapping_mul(b),
            Self::Divide => a.checked_div(b)?,
            Self::Xor => a ^ b,
            Self::And => a & b,
            Self::Or => a | b,
            Self::Left => a.wrapping_shl(bits),
            Self::Right => (a as u64).wrapping_shr(bits) as i64,
            Self::RightSigned => a.wrapping_shr(bits),
            Self::Rest => a.checked_rem(b)?,
            Self::Less => i64::from(a < b),
            Self::AtMost => i64::from(a <= b),
            Self::Equal => i64::from(a == b),
            Self::Unequal => i64::from(a != b),
            Self::Member => return None,
        })
    }

    /// The same on 32 bits.
    pub fn of_half(self, a: u32, b: u32) -> Option<u32> {
        let (x, y) = (i64::from(a as i32), i64::from(b as i32));
        Some(match self {
            Self::Left => a.wrapping_shl(b),
            Self::Right => a.wrapping_shr(b),
            Self::RightSigned => (a as i32).wrapping_shr(b) as u32,
            _ => self.of_whole(x, y)? as u32,
        })
    }
}

/// What a handler can do with one value.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Single {
    Not,
    Negative,
    Flipped,
}

pub const SINGLES: [Single; 3] = [Single::Not, Single::Negative, Single::Flipped];

impl Single {
    pub fn word(self) -> &'static str {
        match self {
            Self::Not => "!",
            Self::Negative => "-",
            Self::Flipped => "~",
        }
    }

    pub fn of(self, number: f64) -> f64 {
        match self {
            Self::Not => f64::from(u8::from(number == 0.0)),
            Self::Negative => -number,
            Self::Flipped => f64::from(!int(number)),
        }
    }

    /// The same on a whole number of 64 bits.
    pub fn of_whole(self, number: i64) -> i64 {
        match self {
            Self::Not => i64::from(number == 0),
            Self::Negative => number.wrapping_neg(),
            Self::Flipped => !number,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operators_work_as_a_page_has_them() {
        assert_eq!(Operator::Left.of(1.0, 33.0), 2.0);
        assert_eq!(Operator::Right.of(-1.0, 0.0), 4_294_967_295.0);
        assert_eq!(Operator::RightSigned.of(-8.0, 1.0), -4.0);
        assert_eq!(Operator::Xor.of(4_294_967_295.0, 1.0), -2.0);
        assert_eq!(Operator::Multiply32.of(65_537.0, 65_537.0), 131_073.0);
        assert_eq!(Operator::Rest.of(-7.0, 3.0), -1.0);
        assert_eq!(Single::Flipped.of(5.0), -6.0);
        assert_eq!(Single::Not.of(0.0), 1.0);
        assert_eq!(int(f64::NAN), 0);
        assert_eq!(int(-1.5), -1);
        assert_eq!(int(4_294_967_296.0 + 5.0), 5);
    }
}
