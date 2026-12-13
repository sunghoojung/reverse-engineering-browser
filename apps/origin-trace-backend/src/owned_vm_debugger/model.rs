//! Evidence and public view types: guest values, snapshots and records the
//! helper reports, and the session views the API serves.
use super::control::Action;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::BTreeSet;

/// A JSON string, never a JSON number, including for the smallest counters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Decimal(pub u64);
impl Serialize for Decimal {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0.to_string())
    }
}
impl<'de> Deserialize<'de> for Decimal {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        if s.is_empty()
            || s.len() > 20
            || (s.len() > 1 && s.starts_with('0'))
            || !s.bytes().all(|b| b.is_ascii_digit())
        {
            return Err(serde::de::Error::custom("expected canonical uint64 string"));
        }
        s.parse().map(Decimal).map_err(serde::de::Error::custom)
    }
}
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Fixture {
    Register,
    Stack,
}
impl Fixture {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Register => "register",
            Self::Stack => "stack",
        }
    }
    pub(super) fn program(self) -> &'static str {
        match self {
            Self::Register => "owned-register-v1",
            Self::Stack => "owned-stack-v1",
        }
    }
}
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Evidence {
    Observed,
    Inferred,
    Unknown,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct GuestValue {
    pub bits: Decimal,
    pub evidence: Evidence,
}
impl GuestValue {
    pub(super) fn valid(&self) -> bool {
        self.evidence != Evidence::Unknown || self.bits.0 == 0
    }
    pub(super) fn unknown() -> Self {
        Self {
            bits: Decimal(0),
            evidence: Evidence::Unknown,
        }
    }
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MemoryCell {
    pub guest_address: Decimal,
    pub value: GuestValue,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    pub pc: Decimal,
    pub pc_evidence: Evidence,
    pub partial: bool,
    pub halted: bool,
    pub registers: Vec<GuestValue>,
    pub stack: Vec<GuestValue>,
    pub memory: Vec<MemoryCell>,
}
impl Snapshot {
    pub(super) fn initial(fixture: Fixture) -> Self {
        Self {
            pc: Decimal(0),
            pc_evidence: Evidence::Observed,
            partial: false,
            halted: false,
            registers: if fixture == Fixture::Register {
                vec![GuestValue::unknown(); 3]
            } else {
                vec![]
            },
            stack: vec![],
            memory: vec![],
        }
    }
    pub(super) fn valid_at(&self, fixture: Fixture, count: u64) -> bool {
        const STACK_COUNTS: [usize; 10] = [0, 1, 2, 1, 0, 1, 1, 1, 1, 1];
        count <= 9
            && self.valid(fixture)
            && self.stack.len()
                == (if fixture == Fixture::Stack {
                    STACK_COUNTS[count as usize]
                } else {
                    0
                })
            && self.memory.len() == usize::from(count >= 4)
            && self.memory.iter().all(|cell| cell.guest_address.0 == 16)
    }
    pub(super) fn valid(&self, fixture: Fixture) -> bool {
        let mut addresses = BTreeSet::new();
        self.pc.0 <= 10
            && (self.pc_evidence != Evidence::Unknown || self.pc.0 == 0)
            && self.registers.len() == (if fixture == Fixture::Register { 3 } else { 0 })
            && self.stack.len() <= (if fixture == Fixture::Stack { 8 } else { 0 })
            && self.memory.len() <= 8
            && self
                .registers
                .iter()
                .chain(self.stack.iter())
                .all(GuestValue::valid)
            && self
                .memory
                .iter()
                .all(|c| c.value.valid() && addresses.insert(c.guest_address))
    }
}
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Location {
    Immediate,
    Register,
    Stack,
    Memory,
}
impl Location {
    pub(super) fn valid(self, index: Decimal) -> bool {
        match self {
            Self::Immediate => index.0 == 0,
            Self::Register | Self::Stack => index.0 < 8,
            Self::Memory => true,
        }
    }
}
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Access {
    Read,
    Write,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Operand {
    pub location: Location,
    pub index: Decimal,
    pub value: GuestValue,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Effect {
    pub access: Access,
    pub location: Location,
    pub index: Decimal,
    pub value: GuestValue,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub sequence: Decimal,
    pub tick: Decimal,
    pub opcode: u32,
    pub opcode_evidence: Evidence,
    pub partial: bool,
    pub operands: Vec<Operand>,
    pub effects: Vec<Effect>,
    pub before: Snapshot,
    pub after: Snapshot,
}
impl Record {
    pub(super) fn valid(&self, fixture: Fixture) -> bool {
        self.sequence.0 > 0
            && self.tick.0 > 0
            && self.opcode <= 8
            && (self.opcode_evidence != Evidence::Unknown || self.opcode == 0)
            && self.operands.len() <= 4
            && self.effects.len() <= 8
            && self.before.valid(fixture)
            && self.after.valid(fixture)
            && self
                .operands
                .iter()
                .all(|o| o.location.valid(o.index) && o.value.valid())
            && self.effects.iter().all(|e| {
                e.location != Location::Immediate && e.location.valid(e.index) && e.value.valid()
            })
    }
}
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RecorderStats {
    pub attempted: Decimal,
    pub recorded: Decimal,
    pub full: Decimal,
    pub malformed: Decimal,
    pub wrong_document: Decimal,
    pub stale_generation: Decimal,
    pub exhausted: Decimal,
    pub expired: Decimal,
    pub partial: Decimal,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Starting,
    Paused,
    Running,
    Pausing,
    Stepping,
    Stopping,
    Halted,
    Stopped,
    Expired,
    Failed,
}
impl State {
    pub(super) fn terminal(self) -> bool {
        matches!(
            self,
            Self::Halted | Self::Stopped | Self::Expired | Self::Failed
        )
    }
}
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Ack {
    Pending,
    Completed,
    Rejected,
    OutcomeUnknown,
}
#[derive(Clone, Debug, Serialize)]
pub struct LastCommand {
    pub command_id: String,
    pub action: Action,
    pub ack: Ack,
}
#[derive(Clone, Debug, Default, Serialize)]
pub struct Diagnostics {
    pub stderr_bytes: Decimal,
    pub stderr_truncated: bool,
}
#[derive(Clone, Debug, Serialize)]
pub struct RecorderView {
    pub session_id: Decimal,
    pub document_id: Decimal,
    pub invocation_id: Decimal,
    pub generation: Decimal,
    pub stats: RecorderStats,
}
#[derive(Clone, Debug, Serialize)]
pub struct SessionView {
    pub backend_instance_id: String,
    pub session_id: String,
    pub run_id: String,
    pub run_generation: Decimal,
    pub provider: &'static str,
    pub target_kind: &'static str,
    pub fixture: Fixture,
    pub program_id: &'static str,
    pub fixture_revision: u32,
    pub program_sha256: String,
    pub program_manifest_scope: &'static str,
    pub build_id: Option<String>,
    pub build_id_scope: &'static str,
    pub pc_units: &'static str,
    pub value_semantics: &'static str,
    pub tick_units: &'static str,
    pub state: State,
    pub control_revision: Decimal,
    pub snapshot_revision: Decimal,
    pub executed_count: Decimal,
    pub retained_count: Decimal,
    pub execution_state_known: bool,
    pub termination_reason: Option<&'static str>,
    pub initial_snapshot: Option<Snapshot>,
    pub current_snapshot: Option<Snapshot>,
    pub records: Vec<Record>,
    pub recorder: RecorderView,
    pub last_command: Option<LastCommand>,
    pub diagnostics: Diagnostics,
    pub disposal_failed: bool,
}
#[derive(Clone, Debug, Serialize)]
pub struct PublicView {
    pub schema: &'static str,
    pub available: bool,
    pub unavailable_reason: Option<&'static str>,
    pub backend_instance_id: String,
    pub session: Option<SessionView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ack: Option<Ack>,
}
