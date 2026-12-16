use std::num::NonZero;

use crate::{
    compiler::{Compiler, CompilerContext},
    file::{File, Section, SectionPermissions, SymDecl, SymDef, SymbolType, SymbolVisibility},
    fmt::pretty_print_list,
    instr::{Address, AddressKind, Instruction, MemoryOperand, Operand, RegisterKind, RelocSym},
    intern::Symbol,
    mach::{FeatureSet, Machine, MachineMode, Register, Regset},
    reloc::RelocValue,
    traits::{AsId, IdType as _, IntoId},
    xva,
};

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub enum XvaTrap {
    Unreachable,
    Abort,
}

impl core::fmt::Display for XvaTrap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unreachable => f.write_str("unreachable"),
            Self::Abort => f.write_str("abort"),
        }
    }
}

bitflags::bitflags! {
    /// Indicates the kinds of operations that cannot pass an optimization gate
    #[derive(Copy, Clone, Debug, Hash, PartialEq, Eq)]
    pub struct BarrierKind : u32 {
        /// Disallows propagating constant values passed the optimization gate
        const PROPAGATE_THROUGH = 0x0000_0001;
        /// Prevents eliding any instructions at all
        const ELIDE_INSTRS = 0x0000_0002;
        /// Prevents eliding the use of registers
        const ELIDE_REGISTERS = 0x0000_0004;
        /// Prevents eliding stores
        const ELIDE_STORE = 0x0000_0008;
        /// Forbids other miscelanius transformations
        const MISC_OPTIMIZATION = 0x0000_0010;
    }
}

impl BarrierKind {
    /// Forbids all optimizations until the barrier ends
    pub const DO_NOT_OPTIMIZE: BarrierKind = BarrierKind::all();
}

impl core::fmt::Display for BarrierKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut sep = "";
        for flag in self.iter() {
            f.write_str(sep)?;
            sep = ", ";
            bitflags::bitflags_match! (flag,
                {
                    BarrierKind::PROPAGATE_THROUGH => f.write_str("propagate through"),
                    BarrierKind::ELIDE_INSTRS => f.write_str("intrusctions"),
                    BarrierKind::ELIDE_REGISTERS => f.write_str("registers"),
                    BarrierKind::ELIDE_STORE => f.write_str("stores"),
                    BarrierKind::DO_NOT_OPTIMIZE => f.write_str("optimize"),
                    _ => Ok(())
                }
            )?;
        }

        Ok(())
    }
}

#[derive(Copy, Clone, Debug, Hash, PartialEq, Eq)]
pub enum NoopKind {
    Normal,
    PauseHint,
}

#[derive(Copy, Clone, Debug, Hash, PartialEq, Eq)]
pub enum UseKind {
    Read,
    Write,
    ReadWrite,
}

impl core::fmt::Display for UseKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UseKind::Read => f.write_str("read"),
            UseKind::Write => f.write_str("write"),
            UseKind::ReadWrite => f.write_str("readwrite"),
        }
    }
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub struct XvaBasicBlock {
    pub label: Symbol,
    pub live_at_start: Vec<XvaRegister>,
    pub body: XvaBlockBody,
}

impl<'a> core::fmt::Display for PrettyPrinter<'a, XvaBasicBlock> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label)?;
        f.write_str(" [")?;
        pretty_print_list(&self.live_at_start, ", ", self.1, self.2).fmt(f)?;
        f.write_str("]:\n")?;

        match &self.body {
            XvaBlockBody::Statement(stmts) => {
                for stmt in stmts {
                    f.write_str("\t")?;
                    PrettyPrinter(stmt, self.1, self.2).fmt(f)?;
                    f.write_str("\n")?;
                }
                Ok(())
            }
        }
    }
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
#[non_exhaustive]
pub enum XvaBlockBody {
    Statement(Vec<XvaStatement>),
}

#[derive(Copy, Clone, Debug, Hash, PartialEq, Eq)]
pub enum Comparison {
    Equal,
    NotEqual,
    SignedLt,
    UnsignedLt,
    SignedGt,
    UnsignedGt,
    SignedLe,
    UnsignedLe,
    SignedGe,
    UnsignedGe,
}

impl core::fmt::Display for Comparison {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Comparison::Equal => f.write_str("=="),
            Comparison::NotEqual => f.write_str("!="),
            Comparison::SignedLt => f.write_str("< (s)"),
            Comparison::UnsignedLt => f.write_str("< (u)"),
            Comparison::SignedGt => f.write_str("> (s)"),
            Comparison::UnsignedGt => f.write_str("> (u)"),
            Comparison::SignedLe => f.write_str("<= (s)"),
            Comparison::UnsignedLe => f.write_str("<= (u)"),
            Comparison::SignedGe => f.write_str(">= (s)"),
            Comparison::UnsignedGe => f.write_str(">= (u)"),
        }
    }
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub enum BranchCmp {
    Compare(Comparison, XvaRegister, XvaOperand),
    Test(XvaRegister),
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
#[non_exhaustive]
pub enum XvaStatement {
    Expr(XvaExpr),
    Write(XvaOperand, XvaType, XvaRegister),
    Jump(Symbol),
    Branch(BranchCmp, Symbol),
    Tailcall {
        dest: XvaOperand,
        params: Regset,
    },
    Call {
        dest: XvaOperand,
        params: Regset,
        ret_val: Regset,
        call_clobber_regs: Regset,
    },
    Return,
    Trap(XvaTrap),
    RawInstr(Instruction),
    OptGate(BarrierKind, u32),
    EndOptGate(u32),
    Noop(NoopKind),
    Elaborated(Vec<XvaStatement>),
    Use(Vec<XvaRegister>, UseKind),
    Fallthrough(Symbol),
    Breakpoint,
}

impl Default for XvaStatement {
    fn default() -> Self {
        XvaStatement::Noop(NoopKind::Normal)
    }
}

impl<'a> core::fmt::Display for PrettyPrinter<'a, XvaStatement> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            XvaStatement::Expr(expr) => PrettyPrinter(expr, self.1, self.2).fmt(f),
            XvaStatement::Write(op, ty, reg) => f.write_fmt(format_args!(
                "write {ty} [{}], {}",
                PrettyPrinter(op, self.1, self.2),
                PrettyPrinter(reg, self.1, self.2)
            )),
            XvaStatement::Branch(cmp, symbol) => {
                f.write_str("branch ")?;
                match cmp {
                    BranchCmp::Compare(cmp, r1, o2) => {
                        f.write_fmt(format_args!(" {} {cmp} {}", self.wrap(r1), self.wrap(o2)))?;
                    }
                    BranchCmp::Test(r) => f.write_fmt(format_args!(" {} ", self.wrap(r)))?,
                }

                f.write_str(symbol)
            }
            XvaStatement::Jump(symbol) => f.write_fmt(format_args!("jump {symbol}")),
            XvaStatement::Tailcall { dest, params } => f.write_fmt(format_args!(
                "tailcall {} ({})",
                PrettyPrinter(dest, self.1, self.2),
                PrettyPrinter(params, self.1, self.2),
            )),
            XvaStatement::Call {
                dest,
                params,
                ret_val,
                call_clobber_regs,
            } => f.write_fmt(format_args!(
                "call {} ({}) -> {} clobbers [{}]",
                PrettyPrinter(dest, self.1, self.2),
                PrettyPrinter(params, self.1, self.2),
                PrettyPrinter(ret_val, self.1, self.2),
                PrettyPrinter(call_clobber_regs, self.1, self.2),
            )),
            XvaStatement::Return => f.write_str("return"),
            XvaStatement::Trap(trap) => f.write_fmt(format_args!("trap {trap}")),
            XvaStatement::RawInstr(instruction) => {
                f.write_str("raw ")?;
                PrettyPrinter(instruction, self.1, self.2).fmt(f)
            }
            XvaStatement::OptGate(barrier_kind, id) => {
                f.write_fmt(format_args!("opt barrier {id} {{{barrier_kind}}}"))
            }
            XvaStatement::EndOptGate(id) => f.write_fmt(format_args!("end opt barrier {id}")),
            XvaStatement::Noop(noop) => match noop {
                NoopKind::Normal => f.write_str("nop"),
                NoopKind::PauseHint => f.write_str("pause"),
            },
            XvaStatement::Elaborated(stmts) => {
                pretty_print_list(stmts, "\n\t", self.1, self.2).fmt(f)
            }
            XvaStatement::Use(reg, kind) => f.write_fmt(format_args!(
                "use {kind} {}",
                pretty_print_list(reg, ", ", self.1, self.2)
            )),
            XvaStatement::Fallthrough(name) => f.write_fmt(format_args!("fallthrough {name}")),
            XvaStatement::Breakpoint => f.write_str("breakpoint"),
        }
    }
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub struct XvaExpr {
    pub dest: XvaRegister,
    pub dest2: Option<XvaRegister>,
    pub op: XvaOpcode,
}

impl<'a> core::fmt::Display for PrettyPrinter<'a, XvaExpr> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        PrettyPrinter(&self.0.dest, self.1, self.2).fmt(f)?;

        if let Some(dest2) = self.0.dest2 {
            f.write_str(", ")?;
            PrettyPrinter(&dest2, self.1, self.2).fmt(f)?;
        }

        f.write_str(" = ")?;

        PrettyPrinter(&self.0.op, self.1, self.2).fmt(f)
    }
}

#[derive(Copy, Clone, Debug, Hash, PartialEq, Eq)]
pub enum XvaConst {
    Bits(u64),
    Label(Symbol),
    Global(Symbol, i64),
}

impl XvaConst {
    pub fn to_direct_rel(
        &self,
        local_address_kind: AddressKind,
        global_address_kind: AddressKind,
    ) -> Operand {
        match self {
            XvaConst::Bits(n) => Operand::Immediate(*n as u128),
            XvaConst::Label(symbol) => Operand::RelSymbol(
                RelocSym {
                    sym: *symbol,
                    kind: local_address_kind,
                },
                None,
            ),
            XvaConst::Global(symbol, disp) => Operand::RelSymbol(
                RelocSym {
                    sym: *symbol,
                    kind: local_address_kind,
                },
                NonZero::new(*disp),
            ),
        }
    }

    pub fn to_direct_abs(
        &self,
        local_address_kind: AddressKind,
        global_address_kind: AddressKind,
    ) -> Operand {
        match self {
            XvaConst::Bits(n) => Operand::Immediate(*n as u128),
            XvaConst::Label(symbol) => Operand::AbsSymbol(
                RelocSym {
                    sym: *symbol,
                    kind: local_address_kind,
                },
                None,
            ),
            XvaConst::Global(symbol, disp) => Operand::AbsSymbol(
                RelocSym {
                    sym: *symbol,
                    kind: global_address_kind,
                },
                NonZero::new(*disp),
            ),
        }
    }

    pub fn to_readable(
        &self,
        local_address_kind: AddressKind,
        global_address_kind: AddressKind,
        supports_rel: bool,
        size_hint: Option<usize>,
    ) -> Operand {
        match self {
            XvaConst::Bits(n) => Operand::Immediate(*n as u128),
            _ => Operand::Memory(MemoryOperand {
                value_size: size_hint,
                addr: self.to_address(local_address_kind, global_address_kind, supports_rel),
            }),
        }
    }

    pub fn to_address(
        &self,
        local_address_kind: AddressKind,
        global_address_kind: AddressKind,
        supports_rel: bool,
    ) -> Address {
        match self {
            XvaConst::Bits(n) => Address {
                segment: None,
                base: None,
                index: None,
                scale: nzlit!(1),
                sym: None,
                disp: NonZero::new((*n) as i64),
                rel: false,
            },
            XvaConst::Label(label) => Address {
                segment: None,
                base: None,
                index: None,
                scale: nzlit!(1),
                sym: Some(RelocSym {
                    sym: *label,
                    kind: local_address_kind,
                }),
                disp: None,
                rel: supports_rel,
            },

            XvaConst::Global(label, disp) => Address {
                segment: None,
                base: None,
                index: None,
                scale: nzlit!(1),
                sym: Some(RelocSym {
                    sym: *label,
                    kind: global_address_kind,
                }),
                disp: NonZero::new(*disp),
                rel: supports_rel,
            },
        }
    }
}

impl core::fmt::Display for XvaConst {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            XvaConst::Bits(v) => f.write_fmt(format_args!("bits {v}")),
            XvaConst::Label(symbol) => f.write_fmt(format_args!("label {symbol}")),
            XvaConst::Global(symbol, val) => f.write_fmt(format_args!("global {symbol}+{val}")),
        }
    }
}

#[derive(Copy, Clone, Debug, Hash, PartialEq, Eq)]
pub enum XvaOperand {
    Register(XvaRegister),
    Const(XvaConst),
    FrameAddr(i32),
}

impl<'a> core::fmt::Display for PrettyPrinter<'a, XvaOperand> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            XvaOperand::Register(reg) => PrettyPrinter(reg, self.1, self.2).fmt(f),
            XvaOperand::Const(cn) => cn.fmt(f),
            XvaOperand::FrameAddr(op) => f.write_fmt(format_args!("frame_addr {op}")),
        }
    }
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub enum XvaOpcode {
    ZeroInit,
    Const(XvaConst),
    Uninit,
    Move(XvaRegister),
    ComputeAddr {
        base: XvaOperand,
        size: u32,
        index: XvaOperand,
    },
    GetFrameAddr(i32),
    BinaryOp {
        op: BinaryOp,
        left: XvaRegister,
        right: XvaOperand,
    },
    CheckedBinaryOp {
        op: BinaryOp,
        mode: CheckMode,
        left: XvaRegister,
        right: XvaOperand,
    },
    UnaryOp {
        op: UnaryOp,
        left: XvaRegister,
    },
    Read(XvaOperand),
    UMul {
        left: XvaRegister,
        right: XvaRegister,
    },
    SMul {
        left: XvaRegister,
        right: XvaRegister,
    },
}

impl<'a> core::fmt::Display for PrettyPrinter<'a, XvaOpcode> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            XvaOpcode::ZeroInit => f.write_str("zeroinit"),
            XvaOpcode::Const(xva) => f.write_fmt(format_args!("const {xva}")),
            XvaOpcode::Uninit => f.write_str("uninit"),
            XvaOpcode::GetFrameAddr(offset) => f.write_fmt(format_args!("frame_addr {offset}")),
            XvaOpcode::Move(reg) => {
                f.write_fmt(format_args!("move {}", PrettyPrinter(reg, self.1, self.2)))
            }
            XvaOpcode::ComputeAddr { base, size, index } => f.write_fmt(format_args!(
                "compaddr {} + {size}*{}",
                PrettyPrinter(base, self.1, self.2),
                PrettyPrinter(index, self.1, self.2)
            )),
            XvaOpcode::BinaryOp { op, left, right } => f.write_fmt(format_args!(
                "{op} {}, {}",
                PrettyPrinter(left, self.1, self.2),
                PrettyPrinter(right, self.1, self.2)
            )),
            XvaOpcode::CheckedBinaryOp {
                op,
                mode,
                left,
                right,
            } => f.write_fmt(format_args!(
                "checked {op} {mode} {}, {}",
                PrettyPrinter(left, self.1, self.2),
                PrettyPrinter(right, self.1, self.2)
            )),
            XvaOpcode::UnaryOp { op, left } => {
                f.write_fmt(format_args!("{op} {}", PrettyPrinter(left, self.1, self.2)))
            }
            XvaOpcode::Read(op) => {
                f.write_fmt(format_args!("read {}", PrettyPrinter(op, self.1, self.2)))
            }
            XvaOpcode::UMul { left, right } => f.write_fmt(format_args!(
                "umul {}, {}",
                PrettyPrinter(left, self.1, self.2),
                PrettyPrinter(right, self.1, self.2)
            )),
            XvaOpcode::SMul { left, right } => f.write_fmt(format_args!(
                "smul {}, {}",
                PrettyPrinter(left, self.1, self.2),
                PrettyPrinter(right, self.1, self.2)
            )),
        }
    }
}

#[derive(Copy, Clone, Debug, Hash, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,
    Not,
}

impl core::fmt::Display for UnaryOp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Neg => f.write_str("neg"),
            Self::Not => f.write_str("not"),
        }
    }
}

#[derive(Copy, Clone, Debug, Hash, PartialEq, Eq)]
pub enum RightShiftMode {
    Unsigned,
    Signed,
}

impl core::fmt::Display for RightShiftMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unsigned => f.write_str("unsigned"),
            Self::Signed => f.write_str("signed"),
        }
    }
}

#[derive(Copy, Clone, Debug, Hash, PartialEq, Eq)]
pub enum BinaryOp {
    Add,
    Sub,
    And,
    Or,
    Xor,
    ShiftLeft(ShiftBehaviour),
    ShiftRight(ShiftBehaviour, RightShiftMode),
}

impl core::fmt::Display for BinaryOp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Add => f.write_str("add"),
            Self::Sub => f.write_str("sub"),
            Self::And => f.write_str("and"),
            Self::Or => f.write_str("or"),
            Self::Xor => f.write_str("xor"),
            Self::ShiftLeft(behaviour) => {
                f.write_str("shl ")?;
                behaviour.fmt(f)
            }
            Self::ShiftRight(behaviour, mode) => {
                f.write_str("shr ")?;
                mode.fmt(f)?;
                f.write_str(" ")?;
                behaviour.fmt(f)
            }
        }
    }
}

#[derive(Copy, Clone, Debug, Hash, PartialEq, Eq)]
pub enum CheckMode {
    CheckSignedOverflow,
    CheckUnsignedOverflow,
}

impl core::fmt::Display for CheckMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::CheckSignedOverflow => f.write_str("sv"),
            Self::CheckUnsignedOverflow => f.write_str("uv"),
        }
    }
}

#[derive(Copy, Clone, Debug, Hash, PartialEq, Eq)]
pub enum ShiftBehaviour {
    AssumeQuantity,
    WrapQuantity,
    UnboundQuantity,
}

impl core::fmt::Display for ShiftBehaviour {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AssumeQuantity => f.write_str("unchecked"),
            Self::WrapQuantity => f.write_str("wrap"),
            Self::UnboundQuantity => f.write_str("unbound"),
        }
    }
}

#[derive(Copy, Clone, Debug, Hash, PartialEq, Eq)]
pub struct XvaType(u64);

impl XvaType {
    pub const VOID: Self = Self(0);

    pub const fn new(size: u64, align: u32, category: XvaCategory) -> Self {
        assert!(align.is_power_of_two(), "Alignment must be a power of 2");
        assert!(size <= 0xF_FFFF_FFFF_FFFF, "Size cannot exceed 2^52");

        Self(size << 6 | ((align.trailing_zeros() as u64) << 58) | (category.encode() as u64))
    }

    pub const fn size(&self) -> u64 {
        (self.0 >> 5) & 0xF_FFFF_FFFF_FFFF
    }

    pub const fn align(&self) -> u32 {
        1 << ((self.0 >> 58) as u32)
    }

    pub const fn category(&self) -> XvaCategory {
        XvaCategory::decode((self.0 & 0x3F) as u8)
    }
}

impl core::fmt::Display for XvaType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.category().fmt(f)?;

        f.write_str("{size: ")?;
        self.size().fmt(f)?;
        f.write_str(", align: ")?;
        self.align().fmt(f)?;
        f.write_str("}")
    }
}

#[derive(Copy, Clone, Debug, Hash, PartialEq, Eq)]
pub enum XvaCategory {
    Null,
    Condition,
    Int,
    Float,
    VectorAny,
    VectorInt,
    VectorFloat,
    Aggregate,
    Custom(RegisterKind),
}

impl XvaCategory {
    const fn encode(&self) -> u8 {
        match self {
            XvaCategory::Null => 0,
            XvaCategory::Condition => 1,
            XvaCategory::Int => 2,
            XvaCategory::Float => 3,
            XvaCategory::VectorAny => 8,
            XvaCategory::VectorInt => 10,
            XvaCategory::VectorFloat => 11,
            XvaCategory::Aggregate => 7,
            XvaCategory::Custom(r) => match r {
                RegisterKind::GeneralPurpose => 0x40,
                RegisterKind::IntegerOnly => 0x41,
                RegisterKind::AddressOnly => 0x42,
                RegisterKind::ScalarFp => 0x43,
                RegisterKind::VectorAny => 0x44,
                RegisterKind::VectorInt => 0x45,
                RegisterKind::VectorFloat => 0x47,
                RegisterKind::VectorBit => 0x46,
                RegisterKind::System => 0x48,
                RegisterKind::ConditionCode => 0x49,
                RegisterKind::Special => 0x4A,
                RegisterKind::AddressSegment => 0x4B,
            },
        }
    }

    const fn decode(val: u8) -> XvaCategory {
        match val {
            0 => Self::Null,
            1 => Self::Condition,
            2 => Self::Int,
            3 => Self::Float,
            7 => Self::Aggregate,
            8 => Self::VectorAny,
            10 => Self::VectorInt,
            11 => Self::VectorFloat,
            0x40 => XvaCategory::Custom(RegisterKind::GeneralPurpose),
            0x41 => XvaCategory::Custom(RegisterKind::IntegerOnly),
            0x42 => XvaCategory::Custom(RegisterKind::AddressOnly),
            0x43 => XvaCategory::Custom(RegisterKind::ScalarFp),
            0x44 => XvaCategory::Custom(RegisterKind::VectorAny),
            0x45 => XvaCategory::Custom(RegisterKind::VectorInt),
            0x47 => XvaCategory::Custom(RegisterKind::VectorBit),
            0x48 => XvaCategory::Custom(RegisterKind::System),
            0x49 => XvaCategory::Custom(RegisterKind::ConditionCode),
            0x4A => XvaCategory::Custom(RegisterKind::Special),
            0x4B => XvaCategory::Custom(RegisterKind::AddressSegment),
            _ => panic!("Illegal Category Encoding"),
        }
    }
}

impl core::fmt::Display for XvaCategory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            XvaCategory::Null => f.write_str("null"),
            XvaCategory::Condition => f.write_str("condition"),
            XvaCategory::Int => f.write_str("int"),
            XvaCategory::Float => f.write_str("float"),
            XvaCategory::VectorAny => f.write_str("vector"),
            XvaCategory::VectorInt => f.write_str("vector<int>"),
            XvaCategory::VectorFloat => f.write_str("vector<float>"),
            XvaCategory::Aggregate => f.write_str("aggregate"),
            XvaCategory::Custom(_) => f.write_str("custom"),
        }
    }
}

#[derive(Copy, Clone, Debug, Hash, PartialEq, Eq)]
pub enum XvaRegister {
    Physical(Register),
    Virtual(XvaDest),
}

impl<'a> core::fmt::Display for PrettyPrinter<'a, XvaRegister> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            XvaRegister::Physical(reg) => f.write_str(self.1.registers().name_of(*reg)),
            XvaRegister::Virtual(virt) => virt.fmt(f),
        }
    }
}

impl XvaRegister {
    pub const fn physical<R: [const] IntoId<Register>>(reg: R) -> Self {
        XvaRegister::Physical(reg.into_id())
    }

    pub fn size(&self, mach: &dyn Machine, mode: MachineMode) -> u64 {
        match self {
            Self::Physical(r) => mach.registers().register_size(*r, mode) as u64,
            Self::Virtual(v) => v.ty.size(),
        }
    }

    pub fn align(&self, mach: &dyn Machine, mode: MachineMode) -> u32 {
        match self {
            Self::Physical(r) => mach.registers().register_align(*r, mode) as u32,
            Self::Virtual(v) => v.ty.align(),
        }
    }

    pub fn category(&self, mach: &dyn Machine, mode: MachineMode) -> XvaCategory {
        match self {
            Self::Physical(r) => mach.registers().register_category(*r, mode),
            Self::Virtual(v) => v.ty.category(),
        }
    }

    pub fn ty(&self, mach: &dyn Machine, mode: MachineMode) -> XvaType {
        match self {
            Self::Physical(r) => XvaType::new(
                mach.registers().register_size(*r, mode) as u64,
                mach.registers().register_align(*r, mode),
                mach.registers().register_category(*r, mode),
            ),
            Self::Virtual(v) => v.ty,
        }
    }
}

#[derive(Copy, Clone, Debug, Hash, PartialEq, Eq)]
pub struct XvaDest {
    pub id: u32,
    pub ty: XvaType,
}

impl core::fmt::Display for XvaDest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("#")?;
        self.id.fmt(f)?;
        f.write_str(": ")?;
        self.ty.fmt(f)
    }
}

#[derive(Copy, Clone, Debug, Hash, PartialEq, Eq, Default)]
pub struct XvaFrameProperties {
    pub frame_size: usize,
    pub frame_align: usize,
    /// The largest power of 2 A, such that the address of the stack when the function is called is guaranteed to be A*v + O for some constant offset O
    pub call_align: usize,
    /// The value O, such that the address of the stack when the function is called is guaranteed to be A*v + O for some constant alignment A
    pub call_align_offset: usize,
    pub has_prologue: bool,
    pub use_frame_pointer: bool,
    pub is_leaf: bool,
    pub features: FeatureSet,

    #[doc(hidden)]
    pub __non_exhaustive: (),
}

impl XvaFrameProperties {
    pub const fn new() -> Self {
        Self {
            frame_size: 0,
            frame_align: 1,
            call_align: 1,
            call_align_offset: 0,
            has_prologue: false,
            use_frame_pointer: false,
            is_leaf: false,
            features: FeatureSet::new(),
            __non_exhaustive: (),
        }
    }
}

impl core::fmt::Display for PrettyPrinter<'_, XvaFrameProperties> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FRAME: size ")?;
        self.frame_size.fmt(f)?;
        f.write_str(", align ")?;
        self.frame_align.fmt(f)?;
        f.write_str("\n")?;

        f.write_str("CALL STACK: ")?;

        f.write_str("align ")?;
        self.call_align.fmt(f)?;
        f.write_str(" offset ")?;
        self.call_align_offset.fmt(f)?;
        f.write_str("\n")?;

        f.write_str("TARGET FEATURES: ")?;

        PrettyPrinter(&self.features, self.1, self.2).fmt(f)?;

        f.write_str("\n")?;

        f.write_str("FLAGS: ")?;

        if self.has_prologue {
            f.write_str("PROLOGUE ")?;
        }

        if self.use_frame_pointer {
            f.write_str("FRAME POINTER ")?;
        }

        if self.is_leaf {
            f.write_str("LEAF ")?;
        }

        f.write_str("\n")
    }
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub struct XvaFunction {
    pub params: Regset,
    pub preserve_regs: Regset,
    pub clobber_regs: Regset,
    pub return_regs: Regset,
    pub prologue: Vec<Instruction>,
    pub body: Vec<XvaBasicBlock>,
    pub frame_properties: XvaFrameProperties,
}

impl<'a> core::fmt::Display for PrettyPrinter<'a, XvaFunction> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PARAMS: ")?;

        PrettyPrinter(&self.params, self.1, self.2).fmt(f)?;
        f.write_str("\n")?;

        f.write_str("PRESERVE REGISTERS: ")?;

        PrettyPrinter(&self.preserve_regs, self.1, self.2).fmt(f)?;
        f.write_str("\n")?;

        f.write_str("CLOBBERS REGISTERS: ")?;

        PrettyPrinter(&self.clobber_regs, self.1, self.2).fmt(f)?;
        f.write_str("\n")?;

        PrettyPrinter(&self.frame_properties, self.1, self.2).fmt(f)?;

        f.write_str("RETURN: ")?;

        PrettyPrinter(&self.return_regs, self.1, self.2).fmt(f)?;
        f.write_str("\n")?;

        if self.prologue.len() > 0 {
            f.write_str("PROLOGUE:\n")?;
            for instr in &self.prologue {
                f.write_str("\t")?;
                PrettyPrinter(instr, self.1, self.2).fmt(f)?;
                f.write_str("\n")?;
            }
        }

        for bb in &self.0.body {
            PrettyPrinter(bb, self.1, self.2).fmt(f)?;
        }

        Ok(())
    }
}

#[derive(Clone, Debug, Hash, PartialEq, Eq, Default)]
pub struct XvaFile {
    pub weak_decls: Vec<Symbol>,
    pub functions: Vec<XvaFunctionDef>,
    pub objects: Vec<XvaObjectDef>,
}

impl XvaFile {
    pub fn pretty_print<'a>(
        &'a self,
        mach: &'a dyn Machine,
        mode: MachineMode,
    ) -> PrettyPrinter<'a, XvaFile> {
        PrettyPrinter(self, mach, mode)
    }

    pub fn lower_mc(&mut self, compiler: &dyn Compiler, context: &CompilerContext) {
        for func in &mut self.functions {
            if func.body.frame_properties.has_prologue {
                func.body.prologue =
                    compiler.emit_prologue(&mut func.body.frame_properties, context.mode);
            }
            for block in &mut func.body.body {
                match &mut block.body {
                    XvaBlockBody::Statement(stmts) => {
                        for stmt in &mut *stmts {
                            compiler.mce_lower(stmt, &func.body.frame_properties, context);
                        }

                        let _stmts = core::mem::take(stmts);

                        opt::flatten_statements(stmts, _stmts);
                    }
                }
            }
        }
    }
}

impl<'a> core::fmt::Display for PrettyPrinter<'a, XvaFile> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for sym in &self.0.weak_decls {
            f.write_fmt(format_args!("extern weak {sym};\n"))?;
        }

        for func in &self.0.functions {
            PrettyPrinter(func, self.1, self.2).fmt(f)?;
        }

        for def in &self.0.objects {
            PrettyPrinter(def, self.1, self.2).fmt(f)?;
        }
        Ok(())
    }
}

#[derive(Copy, Clone, Debug, Hash, PartialEq, Eq)]
pub enum Linkage {
    External,
    Internal,
    Weak,
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub struct XvaFunctionDef {
    pub body: XvaFunction,
    pub linkage: Linkage,
    pub label: Symbol,
    pub section: XvaSection,
}

impl<'a> core::fmt::Display for PrettyPrinter<'a, XvaFunctionDef> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let XvaFunctionDef {
            body,
            linkage,
            label,
            section,
        } = self.0;
        f.write_fmt(format_args!(
            "{linkage} function {label} (section {section}):\n"
        ))?;

        PrettyPrinter(body, self.1, self.2).fmt(f)?;

        f.write_fmt(format_args!("end function {label}\n"))
    }
}

#[derive(Copy, Clone, Debug, Hash, PartialEq, Eq)]
pub enum XvaSectionType {
    ReadOnly,
    ReadWrite,
}

#[derive(Copy, Clone, Debug, Hash, PartialEq, Eq)]
pub enum XvaSection {
    Text,
    RoData,
    Data,
    Bss,
    Explicit(Symbol, XvaSectionType),
    PrivateText,
    Common,
    TlsData,
}

impl core::fmt::Display for Linkage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Linkage::External => f.write_str("external"),
            Linkage::Internal => f.write_str("internal"),
            Linkage::Weak => f.write_str("weak"),
        }
    }
}

impl core::fmt::Display for XvaSection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            XvaSection::Text => f.write_str("text"),
            XvaSection::RoData => f.write_str("rodata"),
            XvaSection::Data => f.write_str("data"),
            XvaSection::Explicit(name, ty) => {
                f.write_str(name.as_str())?;
                f.write_str(" ")?;
                match ty {
                    XvaSectionType::ReadOnly => f.write_str("(rodata)"),
                    XvaSectionType::ReadWrite => f.write_str("(readwrite)"),
                }
            }
            XvaSection::PrivateText => f.write_str("private"),
            XvaSection::Common => f.write_str("common"),
            XvaSection::TlsData => f.write_str("tls data"),
            XvaSection::Bss => f.write_str("bss"),
        }
    }
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub enum XvaObjectBody {
    Data(Vec<u8>),
    Space(usize),
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub struct XvaObjectDef {
    pub ty: XvaType,
    pub body: XvaObjectBody,
    pub relocs: Vec<XvaRelocation>,
    pub linkage: Linkage,
    pub label: Symbol,
    pub section: XvaSection,
}

impl<'a> core::fmt::Display for PrettyPrinter<'a, XvaObjectDef> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.0.linkage.fmt(f)?;
        f.write_str(" def ")?;
        f.write_str(&self.0.label)?;
        f.write_str(" as ")?;
        self.0.ty.fmt(f)?;
        f.write_str(" (in ")?;
        self.0.section.fmt(f)?;
        f.write_str(")")?;

        match &self.0.body {
            XvaObjectBody::Data(body) => {
                for (i, b) in body.iter().enumerate() {
                    if (i & 15) == 0 {
                        f.write_str("\n\t")?;
                    } else {
                        f.write_str(" ")?;
                    }
                    f.write_fmt(format_args!("{b:02x}"))?;
                }
            }
            XvaObjectBody::Space(n) => {
                f.write_fmt(format_args!("\n\tspace {n}"))?;
            }
        }

        f.write_str("\nend def ")?;
        f.write_str(&self.0.label)?;
        f.write_str("\n")
    }
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub struct XvaRelocation {
    pub offset: usize,
    pub reloc: RelocValue,
}

use crate::fmt::PrettyPrinter;

pub mod opt;
pub mod regalloc;

impl XvaFile {
    fn xva_section_to_name(section: XvaSection, sym_name: Symbol) -> (SectionPermissions, Symbol) {
        match section {
            XvaSection::Text => (
                SectionPermissions::EXEC | SectionPermissions::READ,
                Symbol::intern(".text"),
            ),
            XvaSection::RoData => (SectionPermissions::READ, Symbol::intern(".rodata")),
            XvaSection::Data => (
                SectionPermissions::WRITE | SectionPermissions::READ,
                Symbol::intern(".data"),
            ),
            XvaSection::Bss => (
                SectionPermissions::WRITE | SectionPermissions::READ,
                Symbol::intern(".bss"),
            ),
            XvaSection::Explicit(name, ty) => (
                match ty {
                    XvaSectionType::ReadOnly => SectionPermissions::READ,
                    XvaSectionType::ReadWrite => {
                        SectionPermissions::WRITE | SectionPermissions::READ
                    }
                },
                name,
            ),
            XvaSection::PrivateText => (
                SectionPermissions::EXEC | SectionPermissions::READ,
                Symbol::intern(format!(".text.{sym_name}")),
            ),
            XvaSection::Common => (
                SectionPermissions::WRITE | SectionPermissions::READ,
                Symbol::intern("COMMON"),
            ),
            XvaSection::TlsData => (
                SectionPermissions::WRITE | SectionPermissions::READ,
                Symbol::intern(".tdata"),
            ),
        }
    }

    fn xva_section_to_obj_type(section: XvaSection) -> SymbolType {
        match section {
            XvaSection::Common => SymbolType::Common,
            XvaSection::TlsData => SymbolType::Tls,
            _ => SymbolType::Object,
        }
    }

    pub fn write_to_file(
        &self,
        file: &mut File,
        mach: &dyn Machine,
        mode: MachineMode,
    ) -> std::io::Result<()> {
        for obj in &self.weak_decls {
            file.define_symbol(*obj, || crate::file::SymDecl::ExternWeak(None));
        }

        for obj in &self.objects {
            let (perms, sect) = Self::xva_section_to_name(obj.section, obj.label);
            let section = file.get_or_create_section(sect, |name| match obj.section {
                XvaSection::Bss | XvaSection::Common => Section::create_bss(name),
                XvaSection::Text
                | XvaSection::RoData
                | XvaSection::Data
                | XvaSection::Explicit(_, _)
                | XvaSection::PrivateText => Section::create_data(name, perms),

                XvaSection::TlsData => Section::create_tls(name),
            });

            section.require_permissions(perms)?;
            section.align_section(obj.ty.align() as usize)?;

            let offset = section.offset();

            for reloc in &obj.relocs {
                section.write_relocation(reloc.offset as isize, reloc.reloc)?;
            }

            match &obj.body {
                XvaObjectBody::Data(items) => section.write_bytes(items)?,
                XvaObjectBody::Space(n) => section.write_zeros(*n)?,
            }

            file.define_symbol(obj.label, || {
                SymDecl::Def(SymDef {
                    offset: offset,
                    section: sect,
                    ty: Self::xva_section_to_obj_type(obj.section),
                    size: obj.ty.size() as usize,
                    linkage: match obj.linkage {
                        Linkage::External => crate::file::SymbolLinkage::Global,
                        Linkage::Internal => crate::file::SymbolLinkage::Local,
                        Linkage::Weak => crate::file::SymbolLinkage::Weak,
                    },
                    // TODO: Better
                    visibility: match obj.linkage {
                        Linkage::External => SymbolVisibility::DefaultGlobal,
                        Linkage::Internal => SymbolVisibility::DsoLocal,
                        Linkage::Weak => SymbolVisibility::Interposeable,
                    },
                    flags: 0,
                })
            });
        }

        let encoder = mach.as_encoder();

        for func in &self.functions {
            let Some(encoder) = encoder else {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::Unsupported,
                    "Cannot encode a function on this target",
                ));
            };

            let (_, sect) = Self::xva_section_to_name(func.section, func.label);
            let section = file.get_or_create_section(sect, |name| {
                Section::create_data(name, SectionPermissions::READ | SectionPermissions::EXEC)
            });

            section.require_permissions(SectionPermissions::EXEC)?;
            encoder.align_instruction(section)?;

            let offset = section.offset();

            let mut cur_offset = offset;

            for instr in &func.body.prologue {
                cur_offset += encoder.encode_instr(section, instr, mode)?;
            }

            let mut label_offsets = Vec::new();

            for bb in &func.body.body {
                label_offsets.push((bb.label, cur_offset));

                match &bb.body {
                    XvaBlockBody::Statement(stmts) => {
                        for stmt in stmts {
                            match stmt {
                                XvaStatement::RawInstr(instr) => {
                                    cur_offset += encoder.encode_instr(section, instr, mode)?;
                                }
                                XvaStatement::OptGate(_, _)
                                | XvaStatement::EndOptGate(_)
                                | XvaStatement::Noop(_)
                                | XvaStatement::Use(_, _) => {}
                                _ => panic!("Complex XVA not adjusted in "),
                            }
                        }
                    }
                }
            }

            file.define_symbol(func.label, || {
                SymDecl::Def(SymDef {
                    offset: offset,
                    section: sect,
                    ty: SymbolType::Function, // make this support ifunc eventually
                    size: cur_offset as usize,
                    linkage: match func.linkage {
                        Linkage::External => crate::file::SymbolLinkage::Global,
                        Linkage::Internal => crate::file::SymbolLinkage::Local,
                        Linkage::Weak => crate::file::SymbolLinkage::Weak,
                    },
                    // TODO: Better
                    visibility: match func.linkage {
                        Linkage::External => SymbolVisibility::DefaultGlobal,
                        Linkage::Internal => SymbolVisibility::DsoLocal,
                        Linkage::Weak => SymbolVisibility::Interposeable,
                    },
                    flags: 0,
                })
            });

            for (label, offset) in label_offsets {
                file.define_symbol(func.label, || {
                    SymDecl::Def(SymDef {
                        offset: offset,
                        section: sect,
                        ty: SymbolType::Function, // make this support ifunc eventually
                        size: cur_offset as usize,
                        linkage: crate::file::SymbolLinkage::Local,
                        visibility: SymbolVisibility::DsoLocal,
                        flags: 0,
                    })
                });
            }
        }

        Ok(())
    }
}
