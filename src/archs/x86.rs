//! # x86 Support
//!
//! x86 is supported in 16-bit, 32-bit, and 64-bit mode.

use std::num::NonZero;

use crate::{
    archs::x86::encoding::{
        Disp, Evex, EvexExtra, LegacyPrefix, ModRM, Rex, Rm, Scale, SegmentOverride, Sib,
        SsePrefix, X86Instruction, X86Map, X86OpEncoding, X86RegnoR, X86RegnoV,
    },
    fmt::PrettyPrinter,
    instr::{Address, AddressKind, Instruction, MemoryOperand, Operand, RelocSym},
    mach::{
        FeatureSet, MachineMode, MachineSpec, Opcode, Register, RegisterSpec, Regset,
        TargetFeatureSpec,
    },
    traits::{AsId, AsRawId, IdType, Name, TryAsU64Raw, TryIntoU64Raw},
};

#[cfg(feature = "xva")]
use crate::{
    compiler::{CompilerContext, CompilerSpec},
    mach::CompilerWrapper,
    xva::{
        BinaryOp, Comparison, RightShiftMode, XvaCategory, XvaOpcode, XvaOperand, XvaRegister,
        XvaStatement,
    },
};

pub mod encoding;

#[cfg(feature = "asm")]
pub mod asm;

use crate::instr::RegisterKind;

/// The machine mode for X86.
#[derive(Copy, Clone, Debug, Hash, PartialEq, Eq, AsRawId, Name)]
pub enum X86Mode {
    /// 16-bit real mode
    Real,
    /// 16-bit protected mode. This differs from [`X86Mode::Real`] in that certain registers are only available in this mode
    Protected16,
    /// 32-bit protected mode
    Protected,
    /// 64-bit long mode
    Long,
}

impl core::fmt::Display for X86Mode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            X86Mode::Real => f.write_str("16-bit"),
            X86Mode::Protected16 => f.write_str("16-bit (protected)"),
            X86Mode::Protected => f.write_str("32-bit"),
            X86Mode::Long => f.write_str("64-bit"),
        }
    }
}

impl X86Mode {
    const ALL_MODES: [X86Mode; 4] = [
        X86Mode::Real,
        X86Mode::Protected16,
        X86Mode::Protected,
        X86Mode::Long,
    ];

    /// Largest supported [`GprSize`] in the current mode
    pub const fn largest_gpr(&self) -> GprSize {
        match self {
            X86Mode::Real => GprSize::Word,
            X86Mode::Protected16 => GprSize::Word,
            X86Mode::Protected => GprSize::Double,
            X86Mode::Long => GprSize::Quad,
        }
    }

    pub const fn displacement_size(&self) -> GprSize {
        match self {
            X86Mode::Real | X86Mode::Protected16 => GprSize::Word,
            X86Mode::Protected | X86Mode::Long => GprSize::Double,
        }
    }

    /// Convenience function for determining if the current mode supports relative addresses in ModR/M bytes. This is only true on [`X86Mode::Long`]
    pub const fn supports_rel_addr(&self) -> bool {
        matches!(self, X86Mode::Long)
    }

    pub const fn max_standard_gpr(&self) -> u8 {
        match self {
            X86Mode::Long => 16,
            _ => 8,
        }
    }

    /// Convience function for determining if the current mode supports REX.RBX flags (in REX/REX2/VEX/EVEX)
    pub const fn supports_rex(&self) -> bool {
        matches!(self, X86Mode::Long)
    }

    /// Convience function for determining if the current mode supports arbitrary segmentation.
    pub const fn has_segmentation(&self) -> bool {
        !matches!(self, X86Mode::Long)
    }

    pub const fn default_op_size(&self) -> GprSize {
        match self {
            X86Mode::Real | X86Mode::Protected16 => GprSize::Word,
            X86Mode::Protected | X86Mode::Long => GprSize::Double,
        }
    }
}

const impl AsId<MachineMode> for X86Mode {}

macro_rules! def_helper_arms {
    ($var:ident, $($capture:literal)* => $prefix:ident _) => {
        match $var {
            $($capture => ::core::concat!(::core::stringify!($prefix), ::core::stringify!($capture)),)*
            _ => unreachable!()
        }
    };
    ($var:ident, $($capture:literal)* => $prefix:ident _ $suffix:ident) => {
        match $var {
            $($capture => ::core::concat!(::core::stringify!($prefix), ::core::stringify!($capture), ::core::stringify!($suffix)),)*
            _ => unreachable!()
        }
    };
}

macro_rules! def_from_name_arms {
    ($var:ident, $begin:literal..$end:literal @ $($capture:literal)* => $class:ident ( $prefix:ident _)) => {
        match $var {
            $(::core::concat!(::core::stringify!($prefix), ::core::stringify!($capture)) if $begin<= $capture && $capture < $end=> return Self::$class($capture),)*
            _ => {}
        }
    };
    ($var:ident, $begin:literal..$end:literal @ $($capture:literal)* => $class:ident ( $prefix:ident _ $suffix:ident)) => {
        match $var {
            $(::core::concat!(::core::stringify!($prefix), ::core::stringify!($capture), ::core::stringify!($suffix)) if $begin<= $capture && $capture < $end=> return Self::$class($capture),)*
            _ => {}
        }
    };
}

macro_rules! define_x86_registers {
    (#name $name:ident) => {
        ::core::stringify!($name)
    };
    (#name _) => {
        "Unknown Register"
    };
    {
        $(#[$meta:meta])*
        $vis:vis enum $name:ident ($class_enum:ident) {
            $($(#[$var_meta:meta])* $class:ident $(#[norex] $(@ $_norex_tt:tt)?)? [ $($($names:ident)? $(_)?),* $(, #$prefix:ident _ $($suffix:ident)? $begin:literal..$end:literal)?]  $(($size:literal))? @ $category:ident $(($($cat_tt:tt)*))? $(overlaps [$($overlap_var:ident),*])? = $kind:expr),* $(,)?
        }
    } => {
        #[derive(Copy, Clone, Hash, PartialEq, Eq, AsRawId)]
        #[repr(u8)]
        #[non_exhaustive]
        $(#[$meta])*
        $vis enum $name {
            $($(#[$var_meta])* $class (u8)),*
        }

        const _: () = {
            #[repr(C)]
            struct __Concat<$($class),*>($($class),*);

            const fn __count_by_class(__reg: $name) -> usize {
                match __reg {
                    $($name :: $class (_) => ($($(@ $_norex_tt)? 8,)? $(${ignore($prefix)} 32,)? ${count($names)},).0),*
                }
            }

            const __TOTAL_COUNT: usize = $(__count_by_class($name :: $class (0)) +)* 0;

            const fn __make_array<const N: usize, const __CLASS: $class_enum>() -> [$name; N] {
                let mut ret: [$name; N] = unsafe { core::mem::zeroed() };

                let mut i = 0;

                while i < N {
                    ret[i] = match __CLASS { $($class_enum::$class => $name::$class (i as u8)),* };
                    i += 1;
                }

                ret
            }

            const fn __concat<const N: usize, $($class),*>(__helper: __Concat<$($class),*>) -> [$name; N] {
                unsafe { $crate::mem::transmute(__helper) }
            }

            impl $name {
                const ALL_REGISTERS: [$name; __TOTAL_COUNT] = __concat(__Concat(
                    $(__make_array::<{ __count_by_class($name :: $class (0)) }, { $class_enum :: $class}>()),*)
                );
            }
        };

        $(#[$meta])*
        #[derive(Copy, Clone, Hash, PartialEq, Eq, core::marker::ConstParamTy)]
        #[non_exhaustive]
        $vis enum $class_enum {
            $($(#[$var_meta])* $class),*
        }


        impl $name {

            #[doc(hidden)]
            pub const fn from_name_impl(name: &str) -> Self {
                match name {
                    $(
                        $($(::core::stringify!($names) => {
                            Self::$class(${index(1)})
                        })?)*
                    )*

                    __x => {
                        $(
                            $(
                                def_from_name_arms!(__x, $begin..$end @ 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30 31 => $class($prefix _ $($suffix)?));
                            )?
                        )*

                        panic!("Unknown Register")
                    }
                }
            }

            /// Converts the register from the specified name
            #[inline]
            pub fn from_name(name: &str) -> Self {
                Self::from_name_impl(name)
            }

            /// Obtains the class corresponding to the register
            pub const fn class(&self) -> $class_enum {
                match self {
                    $(Self:: $class(_) => $class_enum :: $class),*
                }
            }
        }


        impl Name for $name {
            fn name(&self) -> &'static str {
                match self {
                    $(Self::$class(n) => {
                        match n $(& 0x7 $(# $_norex_tt)?)? {
                            $($(${index(1)} => {
                                ::core::stringify!($names)
                            },)?)*
                            $($begin..$end => {
                                def_helper_arms!(n, 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30 31 => $prefix _ $($suffix)?)
                            })?
                            _ => "**Unknown Register**"
                        }
                    }),*
                }
            }
        }

        impl core::fmt::Debug for $name {
            fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
                f.write_str(self.name())
            }
        }

        impl core::fmt::Display for $name {
            fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
                f.write_str(self.name())
            }
        }

        impl $name {
            const fn kind(&self) -> RegisterKind {
                match self {
                    $(Self::$class(_) => $kind),*
                }
            }

            fn size(&self, m: X86Mode) -> u32 {
                match self {
                    $(Self::$class(_) => ($($size,)? m.largest_gpr().bits() / 8,).0),*
                }
            }

            fn overlaps_impl(&self, other: &X86Register) -> bool {
                match self {
                    $(Self::$class(__n) => {
                        match other {
                            $($(Self::$overlap_var(__n2) => __n == __n2,)*)?
                            _ => false
                        }
                    }),*
                }
            }

            /// Extracts the register number for the register
            pub const fn regno(&self) -> u8 {
                match self {
                    $(Self::$class(__n) => *__n $(& 7 $(@ $_norex_tt)?)?),*
                }
            }

            /// Extracts the category of the register class
            #[cfg(feature = "xva")]
            pub const fn category(&self) -> crate::xva::XvaCategory {
                match self {
                    $(Self::$class(_) => crate::xva::XvaCategory:: $category $(($($cat_tt)*))?,)*
                }
            }
        }

        impl $class_enum {

            pub fn width(&self, m: X86Mode) -> u32 {
                match self {
                    $(Self::$class => ($(8 * $size,)? m.largest_gpr().bits(),).0),*
                }
            }

            pub fn memsize(&self) -> u32 {
                match self {
                    $(#[allow(unreachable_code)] Self:: $class => {
                        $(return $size;)?

                        panic!("Not allowed as memory size");
                    })*
                }
            }
        }
    }
}

define_x86_registers! {
    /// X86 Registers
    pub enum X86Register (X86RegisterClass) {
        /// Byte Type registers
        /// This only supports the first 4 registers of this kind and unifies [`X86RegisterClass::ByteLegacy`] and [`X86RegisterClass::ByteRex`] for these register types
        Byte [al, cl, dl, bl] (1) @ Int = RegisterKind::GeneralPurpose,
        /// Legacy Byte Registers. These access the low bytes (0..4) or high bytes (4..8) of ax, cx, dx, and bx.
        /// They cannot access sp, bp, si, or di, or any extended (Long Mode or apx) GPR
        /// Due to encoding characteristics, the high byte registers cannot be used in any instruction that uses a REX, REX2, or Extended EVEX prefix of any kind
        ByteLegacy #[norex][al, cl, dl, bl, ah, ch, dh, bh] (1) @ Int = RegisterKind::GeneralPurpose,
        /// REX Promoted Byte Registers. These access the low bytes of the corresponding register.
        /// These are only accessible in [`X86Mode::Long`]
        ByteRex[al, cl, dl, bl, spl, bpl, sil, dil, #r _ b 8..32] (1) @ Int overlaps [Word, Double, Quad] = RegisterKind::GeneralPurpose,
        /// Word registers. These access the lower 2 bytes of the full gpr
        Word[ax, cx, dx, bx, sp, bp, si, di, #r _ w 8..32] (2) @ Int overlaps [ByteRex, Double, Quad] = RegisterKind::GeneralPurpose,
        /// Doubleword registers. These access the lower 4 bytes of the full gpr. These are not accessible on [`X86Mode::Real`] (but are in [`X86Mode::Protected16`])
        Double[eax, ecx, edx, ebx, esp, ebp, esi, edi, #r _ d 8..32] (4) @ Int overlaps [ByteRex, Word, Quad] = RegisterKind::GeneralPurpose,
        /// Quadword registers. These access the full GPR. These are only accesible in [`X86Mode::Long`]
        Quad [rax, rcx, rdx, rbx, rsp, rbp, rsi, rdi, #r _ 8..32] (8) @ Int overlaps [ByteRex, Word, Double] = RegisterKind::GeneralPurpose,
        /// Segment Registers.
        Segment #[norex] [es, cs, ss, ds, fs, gs] (2) @ Custom(RegisterKind::AddressSegment) = RegisterKind::AddressSegment,
        /// Segment base registers. Accessible via read{fs,gs}base or msrs
        SegmentBase #[norex] [_, _, _, _, fsbase, gsbase] @ Custom(RegisterKind::AddressOnly) = RegisterKind::AddressOnly,
        /// Floating point stack registers. Note that these correspond to the synthetic registers exposed by fcw.TOP. There is no correspondance for the real fp registers as fp registers
        St [_, #st _ 0..8] (10) @ Float = RegisterKind::ScalarFp,
        /// MMX Technology Registers.
        Mmx #[norex] [_, #mm _ 0..8] (8) @ VectorInt = RegisterKind::VectorInt,
        /// SSE 16-byte xmm registers
        Xmm [_, #xmm _ 0..32] (16) @ VectorAny overlaps [Ymm, Zmm] = RegisterKind::VectorAny,
        /// AVX 32-byte ymm registers
        Ymm [_, #ymm _ 0..32] (32) @ VectorAny overlaps [Xmm, Zmm] = RegisterKind::VectorAny,
        /// AVX-512/AVX10 64-byte zmm registers
        Zmm [_, #zmm _ 0..32] (64) @ VectorAny overlaps [Xmm, Ymm] = RegisterKind::VectorAny,
        /// AMX Tile Registers
        Tmm [_, #tmm _ 0..32] (1024) @ VectorAny = RegisterKind::VectorAny,
        /// AVX-512/AVX10 mask registers
        Kreg [_, #k _ 0..32] (8) @ VectorInt = RegisterKind::VectorBit,
        /// Control Registers. These require a privileged (kernel) context to access
        Control [_, #cr _ 0..32] @ Custom(RegisterKind::System) = RegisterKind::System,
        /// Debug Registers. These require a privileged (kernel) context to access
        Debug [_, #dr _ 0..32] @ Custom(RegisterKind::System) = RegisterKind::System,
        /// Extended (XSAVE) Control Registers. These can be read in any mode (provided the feature is available) but can only be written in privileged code
        ExtControl [_, #xcr _ 0..32] (8) @ Custom(RegisterKind::System) = RegisterKind::System,
        /// Synthetic register group for the 3 system registers maintained by x87 (fcw: Floating-point Control Word, fsw: Floating-point Status word, and ftw: Floating-point Tag Word)
        X87SysReg [fcw, fsw, ftw] (2) @ Custom(RegisterKind::System) = RegisterKind::System,
        /// Synthetic register group for the mxcsr register
        SseSysReg [mxcsr] (4) @ Custom(RegisterKind::System) = RegisterKind::System,

        Flags [cf, _, pf, _, af, _, zf, sf, _, _, _, of] (1) @ Condition = RegisterKind::ConditionCode,
    }
}

/// Type that describes the supported sizes of general purpose registers
/// [`GprSize`] can be used to convert general purpose registers between the four possibly [`GprSize`]s or to obtain one of the first 8 GPRs
#[derive(Copy, Clone, Debug, Hash, PartialEq, Eq)]
pub enum GprSize {
    /// Byte (8-bit) register size
    Byte,
    /// Word (16-bit) register size
    Word,
    /// Doubleword (32-bit) register size
    Double,
    /// Quadword (64-bit) register size
    Quad,
}

impl GprSize {
    /// The size, in bytes, of the [`GprSize`]
    pub const fn size(self) -> u32 {
        match self {
            Self::Byte => 1,
            Self::Word => 2,
            Self::Double => 4,
            Self::Quad => 8,
        }
    }

    /// Creates a [`GprSize`] from a valid size
    ///
    /// ## Panics
    /// Panics if the size is not a power of 2 less than or equal to 8
    pub const fn from_size(val: u32) -> Self {
        match val.next_power_of_two() {
            1 => Self::Byte,
            2 => Self::Word,
            4 => Self::Double,
            8 => Self::Quad,
            _ => panic!("Invalid size class"),
        }
    }

    /// Obtains the width (in bits) of the [`GprSize`].
    pub const fn bits(self) -> u32 {
        match self {
            Self::Byte => 8,
            Self::Word => 16,
            Self::Double => 32,
            Self::Quad => 64,
        }
    }
}

/// Helper enum for creating general purpose registers
#[derive(Copy, Clone, Debug, Hash, PartialEq, Eq)]
#[allow(non_camel_case_types)]
#[repr(u8)]
pub enum GprName {
    /// The `rAX` register
    ax,
    /// The `rCX` register
    cx,
    /// The `rDX` register
    dx,
    /// The `rBX` register
    bx,
    /// The `rSP` register
    sp,
    /// The `rBP` register
    bp,
    /// The `rSI` register
    si,
    /// The `rDI` register
    di,
    /// The `R8` register
    r8,
    /// The `R9` register
    r9,
    /// The `R10` register
    r10,
    /// The `R11` register
    r11,
    /// The `R12` register
    r12,
    /// The `R13` register
    r13,
    /// The `R14` register
    r14,
    /// The R15 Register
    r15,
}

impl GprName {
    pub const AX_REGNO: u8 = Self::ax as u8;
    pub const CX_REGNO: u8 = Self::bx as u8;
    pub const DX_REGNO: u8 = Self::dx as u8;
    pub const BX_REGNO: u8 = Self::bx as u8;
    pub const SP_REGNO: u8 = Self::sp as u8;
    pub const BP_REGNO: u8 = Self::bp as u8;
    pub const SI_REGNO: u8 = Self::si as u8;
    pub const DI_REGNO: u8 = Self::di as u8;

    /// Converts to the corresponding [`X86Register`] given the [`GprSize`]
    ///
    /// [`sp`][GprName::sp], [`bp`][GprName::bp], [`si`][GprName::si], and [`di`][GprName::di] are only accessible as [`GprSize::Byte`] in [`X86Mode::Long`]
    pub const fn as_reg(self, size: GprSize) -> X86Register {
        let regno = self as u8;
        match size {
            GprSize::Byte => {
                if regno < 4 {
                    X86Register::Byte(regno)
                } else {
                    X86Register::ByteRex(regno)
                }
            }
            GprSize::Word => X86Register::Word(regno),
            GprSize::Double => X86Register::Double(regno),
            GprSize::Quad => X86Register::Quad(regno),
        }
    }

    pub const fn from_regno(n: u8) -> Self {
        if n > 16 {
            panic!("GprName::from_regno only supports 4-bit register number")
        }

        unsafe { core::mem::transmute(n) }
    }
}

/// The size of an xmm/ymm/zmm register. Allows converting between registers in these classes
#[derive(Copy, Clone, Debug, Hash, PartialEq, Eq)]
pub enum XmmSize {
    /// The xmm (16-byte) register size
    Xmm,
    ///The ymm (32-byte) register size
    Ymm,
    /// The zmm (64-byte) register size
    Zmm,
}

impl core::fmt::Display for XmmSize {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            XmmSize::Xmm => f.write_str("xmm"),
            XmmSize::Ymm => f.write_str("ymm"),
            XmmSize::Zmm => f.write_str("zmm"),
        }
    }
}

impl X86Register {
    /// Promotes a general purpose register to the specified one given [`GprSize`]
    ///
    /// See [`GprName::as_reg`]
    ///
    /// ## Panics
    /// Panics if `*self` is not a General Purpose Register
    pub const fn promote_gpr(&self, new_size: GprSize) -> X86Register {
        match (self, new_size) {
            (Self::ByteLegacy(n), GprSize::Byte) if *n < 4 => Self::Byte(*n),
            (Self::ByteLegacy(n), GprSize::Word) if *n < 4 => Self::Word(*n),
            (Self::ByteLegacy(n), GprSize::Double) if *n < 4 => Self::Double(*n),
            (Self::ByteLegacy(n), GprSize::Quad) if *n < 4 => Self::Quad(*n),
            (Self::ByteLegacy(n), GprSize::Byte) => Self::ByteLegacy(*n),
            (
                Self::ByteRex(n) | Self::Byte(n) | Self::Word(n) | Self::Double(n) | Self::Quad(n),
                GprSize::Byte,
            ) => {
                if *n < 4 {
                    Self::Byte(*n)
                } else {
                    Self::ByteRex(*n)
                }
            }
            (
                Self::ByteRex(n) | Self::Byte(n) | Self::Word(n) | Self::Double(n) | Self::Quad(n),
                GprSize::Word,
            ) => Self::Word(*n),
            (
                Self::ByteRex(n) | Self::Byte(n) | Self::Word(n) | Self::Double(n) | Self::Quad(n),
                GprSize::Double,
            ) => Self::Double(*n),
            (
                Self::ByteRex(n) | Self::Byte(n) | Self::Word(n) | Self::Double(n) | Self::Quad(n),
                GprSize::Quad,
            ) => Self::Quad(*n),
            _ => panic!("Not a GPR"),
        }
    }

    /// Obtains the [`GprSize`] of the current register, if it is a GPR, or returns [`None`] otherwise.
    pub const fn gpr_size(&self) -> Option<GprSize> {
        match self {
            Self::Byte(_) | Self::ByteRex(_) | Self::ByteLegacy(_) => Some(GprSize::Byte),
            Self::Word(_) => Some(GprSize::Word),
            Self::Double(_) => Some(GprSize::Double),
            Self::Quad(_) => Some(GprSize::Quad),
            _ => None,
        }
    }

    /// Promotes Xmm/Ymm/Zmm registers to the specified [`XmmSize`].
    ///
    /// ## Panics
    /// Panics if `*self` is not an `xmm`, `ymm`, or `zmm` register
    pub const fn promote_xmm(&self, new_size: XmmSize) -> X86Register {
        match (self, new_size) {
            (Self::Xmm(n) | Self::Ymm(n) | Self::Zmm(n), XmmSize::Xmm) => Self::Xmm(*n),
            (Self::Xmm(n) | Self::Ymm(n) | Self::Zmm(n), XmmSize::Ymm) => Self::Ymm(*n),
            (Self::Xmm(n) | Self::Ymm(n) | Self::Zmm(n), XmmSize::Zmm) => Self::Zmm(*n),
            _ => panic!("Not a Vector Register"),
        }
    }

    /// Obtains the [`XmmSize`] of the current register, if it is a xmm/ymm/zmm register, or returns [`None`] otherwise.
    pub const fn xmm_size(&self) -> Option<XmmSize> {
        match self {
            Self::Xmm(_) => Some(XmmSize::Xmm),
            Self::Ymm(_) => Some(XmmSize::Ymm),
            Self::Zmm(_) => Some(XmmSize::Zmm),
            _ => None,
        }
    }

    /// Determines if the `*self` is usable in the specified [`X86Mode`].
    pub const fn valid_in_mode(&self, mode: X86Mode) -> bool {
        let is_64_bit = matches!(mode, X86Mode::Long);
        let allow_protection = !matches!(mode, X86Mode::Real); // No 

        if self.regno() > 8 && !is_64_bit {
            return false;
        }

        match self {
            X86Register::Ymm(_) | X86Register::Zmm(_) | X86Register::ExtControl(_)
                if !allow_protection =>
            {
                false
            }
            X86Register::Double(_) | X86Register::Debug(_) | X86Register::Control(_)
                if !allow_protection =>
            {
                false
            }
            X86Register::Quad(_) if !is_64_bit => false,
            X86Register::ByteRex(_) if !is_64_bit => false,
            _ => true,
        }
    }
}

const impl AsId<Register> for X86Register {}

impl RegisterSpec for X86Register {
    type MachineMode = X86Mode;
    fn kind(&self) -> RegisterKind {
        self.kind()
    }

    fn size(&self, mode: X86Mode) -> u32 {
        self.size(mode)
    }

    fn align(&self, mode: Self::MachineMode) -> u32 {
        match self {
            Self::St(_) => 2,
            _ => self.size(mode),
        }
    }

    fn overlaps(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Byte(n @ 0..4), Self::ByteRex(n2 @ 0..4))
            | (Self::ByteRex(n @ 0..4), Self::Byte(n2 @ 0..4)) => n == n2,
            (
                Self::Byte(n),
                Self::Word(n2 @ 0..4) | Self::Double(n2 @ 0..4) | Self::Quad(n2 @ 0..4),
            )
            | (
                Self::Word(n2 @ 0..4) | Self::Double(n2 @ 0..4) | Self::Quad(n2 @ 0..4),
                Self::Byte(n),
            ) => (*n & 3) == *n2,
            (Self::Mmx(m), Self::St(n)) | (Self::St(n), Self::Mmx(m)) => (*n & 7) == ((8 - *m) & 7),
            _ => self.overlaps_impl(other),
        }
    }

    #[cfg(feature = "xva")]
    fn category(&self, _: Self::MachineMode) -> crate::xva::XvaCategory {
        self.category()
    }

    fn from_bit(bit: u32, mode: Self::MachineMode) -> Option<Self> {
        match bit {
            n @ 0..0x20 => match mode {
                X86Mode::Real | X86Mode::Protected16 => Some(X86Register::Word(n as u8)),
                X86Mode::Protected => Some(X86Register::Double(n as u8)),
                X86Mode::Long => Some(X86Register::Quad(n as u8)),
            },
            n @ 0x20..0x40 => Some(X86Register::Xmm((n & 31) as u8)),
            n @ 0x40..0x46 => Some(X86Register::Segment((n & 7) as u8)),
            n @ 0x48..0x4C => Some(X86Register::ByteLegacy((n & 7) as u8)),
            n @ 0x50..0x58 => Some(X86Register::Tmm((n & 7) as u8)),
            n @ 0x58..0x60 => Some(X86Register::Kreg((n & 7) as u8)),
            n @ 0x60..0x68 => Some(X86Register::St((n & 7) as u8)),
            n @ 0x68..0x6C => Some(X86Register::X87SysReg((n & 3) as u8)),
            n @ 0x6C..0x6D => Some(X86Register::SseSysReg((n & 3) as u8)),
            n @ 0x74..0x76 => Some(X86Register::SegmentBase((n & 7) as u8)),
            _ => None,
        }
    }

    fn regmap_bit(self) -> Option<u32> {
        match self {
            X86Register::ByteLegacy(n @ 4..7) => Some(0x48 | n as u32),
            X86Register::ByteLegacy(n)
            | X86Register::Byte(n)
            | X86Register::ByteRex(n)
            | X86Register::Word(n)
            | X86Register::Double(n)
            | X86Register::Quad(n) => Some(n as u32),
            X86Register::Segment(n) => Some(0x40 | n as u32),
            X86Register::SegmentBase(n) => Some(0x70 | n as u32),
            X86Register::St(n) => Some(0x60 | (n & 7) as u32),
            X86Register::Mmx(n) => Some(0x60 | ((8 - n) & 7) as u32),
            X86Register::Xmm(n) | X86Register::Ymm(n) | X86Register::Zmm(n) => {
                Some(0x20 | n as u32)
            }
            X86Register::Tmm(n) => Some(0x50 | n as u32),
            X86Register::Kreg(n) => Some(0x58 | n as u32),
            X86Register::Control(_) | X86Register::Debug(_) | X86Register::ExtControl(_) => None,
            X86Register::X87SysReg(n) => Some(0x68 | n as u32),
            X86Register::SseSysReg(n) => Some(0x6C | n as u32),
            X86Register::Flags(_) => None,
        }
    }

    fn supported_registers(features: &FeatureSet, mode: Self::MachineMode) -> crate::mach::Regset {
        let max_gpr = mode.max_standard_gpr();
        let max_egpr = if mode.supports_rex() && features.contains_feature(&X86TargetFeature::ApxF)
        {
            32
        } else {
            max_gpr
        };
        let mut base_regs = Regset::from_registers(
            (0..max_egpr)
                .map(GprName::from_regno)
                .map(|r| r.as_reg(mode.largest_gpr())),
        );

        if mode.has_segmentation() {
            base_regs.insert_registers(crate::x86_registers!(cs, ss, ds, es));
        }

        if features.contains_feature(&X86TargetFeature::Fsgs) || !mode.has_segmentation() {
            base_regs.insert_registers(crate::x86_registers!(fs, gs))
        }

        if !mode.has_segmentation() && features.contains_feature(&X86TargetFeature::FsgsBase) {
            base_regs.insert_registers(crate::x86_registers!(fsbase, gsbase))
        }
        if features.contains_feature(&X86TargetFeature::X87) {
            base_regs.insert_registers(crate::x86_registers!(fcw, ftw, fsw))
        }

        if features.contains_feature(&X86TargetFeature::X87)
            || features.contains_feature(&X86TargetFeature::Mmx)
        {
            base_regs.insert_registers((0..8).map(X86Register::St));
        }

        if features.contains_feature(&X86TargetFeature::Sse) {
            base_regs.insert_registers(crate::x86_registers!(mxcsr));
            let max_sse = if mode.supports_rex()
                && (features.contains_feature(&X86TargetFeature::Avx512f)
                    || features.contains_feature(&X86TargetFeature::Avx10))
            {
                32
            } else {
                max_gpr
            };
            base_regs.insert_registers((0..max_sse).map(X86Register::Xmm));
        }

        if features.contains_feature(&X86TargetFeature::Avx512f) {
            base_regs.insert_registers((0..8).map(X86Register::Kreg));
        }

        if features.contains_feature(&X86TargetFeature::AmxTile) {
            base_regs.insert_registers((0..8).map(X86Register::Tmm))
        }

        base_regs
    }
}

/// Expands to a constant array of [`X86Register`]s with the specified name
/// Fails to compile if any register is invalid
#[macro_export]
macro_rules! x86_registers {
    [$($reg:ident),* $(,)?] => {
        const { [$($crate::x86_register!($reg)),*]}
    }
}

/// Expands to a constant [`X86Register`] with the specified name.
/// Fails to compile if the register is invalid
#[macro_export]
macro_rules! x86_register {
    [$reg:ident] => {
        const { $crate::archs::x86::X86Register::from_name_impl(::core::stringify!($reg))}
    }
}

/// Enum for the kind of opcodes. Useful for Encoding

pub enum X86OperandKind {
    /// Register operand with the specified class
    Register(X86RegisterClass),
    /// Immediate operand
    Immediate(X86RegisterClass),
    /// Memory operand with the specified data size
    Memory(Option<X86RegisterClass>),
    /// Relative Address
    RelAddr(GprSize),
    Vsib(Option<X86RegisterClass>),
}

impl X86OperandKind {
    pub fn operand_matches(&self, op: &Operand, mode: X86Mode) -> bool {
        match (self, op) {
            (X86OperandKind::Register(rc), Operand::Register(reg)) => {
                let reg: X86Register = reg.downcast().unwrap();

                reg.class() == *rc
            }
            (X86OperandKind::Register(x86_register_class), _) => false,
            (X86OperandKind::Immediate(cl), Operand::Immediate(val)) => {
                let sval = (*val) as i128;
                let sz = cl.memsize();

                match sz {
                    1 => (0..256).contains(val) | (-128..128).contains(&sval),
                    2 => (0..65536).contains(val) | (-32768..32768).contains(&sval),
                    4 => {
                        (0..((u32::MAX as u128) + 1)).contains(val)
                            | ((i32::MIN as i128)..((i32::MAX as i128) + 1)).contains(&sval)
                    }
                    8 => {
                        (0..((u64::MAX as u128) + 1)).contains(val)
                            | ((i64::MIN as i128)..((i64::MAX as i128) + 1)).contains(&sval)
                    }
                    10 => (0..(1 << 80)).contains(val) | ((!0 << 79)..(1 << 79)).contains(&sval),
                    16 => true,
                    _ => panic!("Size not allowed in immediate"),
                }
            }
            (X86OperandKind::Immediate(_), Operand::AbsSymbol(..))
            | (X86OperandKind::Immediate(_), Operand::RelSymbol(..)) => true,
            (X86OperandKind::Immediate(_), _) => false,
            (X86OperandKind::Memory(cl), Operand::Memory(mem)) => {
                if let Some(cl) = cl {
                    let sz = cl.memsize();

                    if Some(sz as usize) != mem.value_size {
                        return false;
                    }
                }

                if mem.addr.rel && !mode.supports_rel_addr() {
                    return false;
                }

                match mem.addr.index.and_then(Register::downcast::<X86Register>) {
                    Some(X86Register::Word(_) | X86Register::Double(_) | X86Register::Quad(_)) => {}
                    None => {}
                    _ => return false,
                }

                match mem.addr.scale.get() {
                    1 | 2 | 4 | 8 => true,
                    _ => false,
                }
            }
            (X86OperandKind::Memory(_), _) => false,
            (X86OperandKind::RelAddr(sz), Operand::RelSymbol(_, _))
                if *sz == mode.displacement_size() =>
            {
                true
            }
            (X86OperandKind::RelAddr(_), _) => false,
            (X86OperandKind::Vsib(cl), Operand::Memory(mem)) => {
                if let Some((cl, value_size)) = cl.zip(mem.value_size) {
                    let sz = cl.memsize() as usize;

                    if sz != value_size {
                        return false;
                    }
                }

                if mem.addr.rel {
                    return false;
                }

                match mem.addr.index.and_then(Register::downcast::<X86Register>) {
                    Some(X86Register::Xmm(_) | X86Register::Ymm(_) | X86Register::Zmm(_)) => {}
                    _ => return false,
                }

                match mem.addr.scale.get() {
                    1 | 2 | 4 | 8 => true,
                    _ => false,
                }
            }
            (X86OperandKind::Vsib(_), _) => false,
        }
    }
}

#[derive(Copy, Clone, Debug, Hash, PartialEq, Eq)]
pub enum X86OperandEncoding {
    Imp,
    ImpMemSrc,
    ImpMemDest,
    Abs(GprSize),
    Rel(GprSize),
    Moff64,
    AbsPtr(GprSize),
    I(GprSize),
    M,
    R,
    O,
    Im4,
    V,
    K,
}

#[derive(Copy, Clone, Debug, Hash, PartialEq, Eq)]
pub enum X86EvexEncodingKind {
    Avx512 { w: bool, b: bool },
    VexPromoted { w: bool, nf: bool },
    LegacyPromoted { nf: bool },
}

#[derive(Copy, Clone, Debug, Hash, PartialEq, Eq)]
pub enum X86EncodingPrefix {
    Default,
    Vex { w: bool },
    Xop { w: bool },
    Evex { evex_kind: X86EvexEncodingKind },
}

struct X86OpcodeSpec<'a> {
    op_enc: &'a [X86OperandEncoding],
    ops: &'a [Operand],
    encoding_prefixes: &'a [X86EncodingPrefix],

    opcode: u32,
    op_ext: Option<X86RegnoR>,
    op_size: Option<GprSize>,
    def_op_size: GprSize,
    addr_size: Option<GprSize>,
    force_xmm_size: Option<XmmSize>,

    allowed_prefixes: &'a [X86Opcode],
}

enum X86DefaultOpsizeMode {
    Default,
    Long,
}

impl X86DefaultOpsizeMode {
    fn opsize(&self, mode: X86Mode) -> GprSize {
        match self {
            X86DefaultOpsizeMode::Default => mode.default_op_size(),
            X86DefaultOpsizeMode::Long => mode.largest_gpr(),
        }
    }
}

#[derive(Copy, Clone, Debug, Hash, PartialEq, Eq)]
#[repr(u8)]
pub enum ConditionCode {
    Overflow = 0,
    NotOverflow = 1,
    Carry = 2,
    NotCarry = 3,
    Zero = 4,
    NotZero = 5,
    BelowEqual = 6,
    Above = 7,
    Sign = 8,
    NotSign = 9,
    ParityEven = 10,
    ParityOdd = 11,
    Less = 12,
    GreaterEqual = 13,
    LessEqual = 14,
    Greater = 15,
}

const impl TryAsU64Raw for ConditionCode {
    fn from_val(val: u64) -> Option<Self> {
        if val < 16 {
            Some(unsafe { core::mem::transmute(val as u8) })
        } else {
            None
        }
    }
}

const impl TryIntoU64Raw for ConditionCode {
    fn into_u64(self) -> u64 {
        self as u64
    }
}

macro_rules! x86_instructions {
    {
        $(#[$meta:meta])*
        $vis:vis enum $name:ident {
            $(!prefix $(#[$prefix_meta:meta])* $prefix_name:ident ($prefix_mnemonic:literal) = $prefix_opcode:literal;)*
            $($(#[$instr_meta:meta])*  $instr_name:ident ($mnemonic:literal) $($(osize $opsize_spec:ident)? $(+CC $(@$_cc_t:tt)?)? {
                $($(osize $osize:ident $(spec $instr_opsize_spec:ident)?)? $(asize $asize:ident)? $(xsize $xsize:ident)? $(prefixes [$($allowed_prefix:ident),* $(,)?])? [$($enc:ident $(($($enc_tt:tt)*))? @ $($op:ident $(($($op_tt:tt)*))?)|+),* $(,)?] $($mode:pat)? => $($($encoding_prefixes:ident $({$($encp_tt:tt)*})?)|+)? $opcode:literal $(/ $r_opext:literal)?),+ $(,)?
            })? $(= ALU $alu_pos:literal)?;)*
        }
    } => {

        #[derive(Copy, Clone, Debug, Hash, PartialEq, Eq, AsRawId)]
        $(#[$meta])*
        $vis enum $name {
            $(
                #[doc = ::core::concat!("The `", $prefix_mnemonic, "` prefix")]
                $(#[$prefix_meta])*
                $prefix_name,
            )*
            $(
                #[doc = ::core::concat!("The `", $mnemonic, "` instruction")]
                $(#[$instr_meta])*
                $instr_name $($((ConditionCode $(@$_cc_t)?))?)?
            ),*
        }

        impl $name {

            const OPCODE_COUNT: usize = {

                0 $(
                    ${ignore($instr_name)}
                    + ($($(16, $($_cc_t)?)?)? 1,).0
                )* + ${count($prefix_name)}
            };

            const ALL_OPCODES: [Self; Self::OPCODE_COUNT] = [$(Self::$prefix_name,)* $(
                Self::$instr_name
                $($((ConditionCode::Overflow) $(# $_cc_t)?,
                Self::$instr_name (ConditionCode::NotOverflow),
                Self::$instr_name (ConditionCode::Carry),
                Self::$instr_name (ConditionCode::NotCarry),
                Self::$instr_name (ConditionCode::Zero),
                Self::$instr_name (ConditionCode::NotZero),
                Self::$instr_name (ConditionCode::BelowEqual),
                Self::$instr_name (ConditionCode::Above),
                Self::$instr_name (ConditionCode::Sign),
                Self::$instr_name (ConditionCode::NotSign),
                Self::$instr_name (ConditionCode::ParityEven),
                Self::$instr_name (ConditionCode::ParityOdd),
                Self::$instr_name (ConditionCode::Less),
                Self::$instr_name (ConditionCode::GreaterEqual),
                Self::$instr_name (ConditionCode::LessEqual),
                Self::$instr_name (ConditionCode::Greater)
                )?)?
            ),*];
        }

        const impl  $crate::traits::AsId<$crate::mach::Opcode> for $name {}

        impl $crate::traits::Name for $name {
            fn name(&self) -> &'static str {
                match self {
                    $(Self::$prefix_name => $prefix_mnemonic,)*
                    $(Self::$instr_name $($((cc $(# $_cc_t)?))?)? => {
                        match ((), $($(cc $(# $_cc_t)?)?)?) {
                            $($(
                                (() $(# $_cc_t)?, ConditionCode::Overflow) => ::core::concat!($mnemonic, "o"),
                                ((), ConditionCode::NotOverflow) => ::core::concat!($mnemonic, "no"),
                                ((), ConditionCode::Carry) => ::core::concat!($mnemonic, "c"),
                                ((), ConditionCode::NotCarry) => ::core::concat!($mnemonic, "nc"),
                                ((), ConditionCode::Zero) => ::core::concat!($mnemonic, "z"),
                                ((), ConditionCode::NotZero) => ::core::concat!($mnemonic, "nz"),
                                ((), ConditionCode::BelowEqual) => ::core::concat!($mnemonic, "be"),
                                ((), ConditionCode::Above) => ::core::concat!($mnemonic, "a"),
                                ((), ConditionCode::Sign) => ::core::concat!($mnemonic, "s"),
                                ((), ConditionCode::NotSign) => ::core::concat!($mnemonic, "ns"),
                                ((), ConditionCode::ParityEven) => ::core::concat!($mnemonic, "pe"),
                                ((), ConditionCode::ParityOdd) => ::core::concat!($mnemonic, "po"),
                                ((), ConditionCode::Less) => ::core::concat!($mnemonic, "l"),
                                ((), ConditionCode::GreaterEqual) => ::core::concat!($mnemonic, "ge"),
                                ((), ConditionCode::LessEqual) => ::core::concat!($mnemonic, "le"),
                                ((), ConditionCode::Greater) => ::core::concat!($mnemonic, "g"),
                            )?)?
                            _ => $mnemonic
                        }
                    }),*
                }
            }
        }

        impl $name {
            fn spec<'a>(&self, oprs: &'a [Operand], mode: X86Mode) -> Option<X86OpcodeSpec<'a>> {

                #[allow(unused_imports)]
                match *self {
                    $(Self::$prefix_name => unreachable!(),)*
                    $(
                        Self::$instr_name $($((cc $(# $_cc_t)?))?)? => {
                            $(
                                let opcode_disp = 0u32 $(+ (cc as u32) $(# $_cc_t)?)?;
                                let default_opsize = ($(const { X86DefaultOpsizeMode::$opsize_spec },)? X86DefaultOpsizeMode::Default,).0;
                                $(
                                    if (|| {
                                        $({use X86Mode::*; if let $mode = mode {} else {return false;}})?

                                        true $( &&
                                            ({
                                                use X86RegisterClass::*;
                                                use X86OperandKind::*;
                                                let op = &oprs[${index()}];

                                                $(({
                                                    let opkind = $op $(($($op_tt)*))?;

                                                    opkind.operand_matches(op, mode)
                                                }))||+
                                            })
                                        )*
                                    })() {
                                        use GprSize::*;
                                        use X86OperandEncoding::*;

                                        let per_spec_default_opsize = ($($(const { X86DefaultOpsizeMode:: $instr_opsize_spec},)?)? default_opsize,).0;

                                        return Some(X86OpcodeSpec {
                                            op_enc: const { &[$($enc $(($($enc_tt)*))?),*]},
                                            encoding_prefixes: ($(const{&[$(X86EncodingPrefix:: $encoding_prefixes $(($($encp_tt)*))?),*]},)? const { &[X86EncodingPrefix::Default]},).0,
                                            opcode: $opcode + opcode_disp,
                                            op_ext: ($(const { Some(X86RegnoR::new($r_opext))},)? None::<X86RegnoR>,).0,
                                            ops: oprs,
                                            op_size: ($(const {Some($osize)},)? None::<GprSize>,).0,
                                            addr_size: ($(const {Some($asize)},)? None::<GprSize>,).0,
                                            def_op_size: per_spec_default_opsize.opsize(mode),
                                            allowed_prefixes: const { &[$($($allowed_prefix),*)?]},
                                            force_xmm_size: ($(const { Some($xsize)},)? None::<XmmSize>,).0,
                                        })

                                    }
                                )*
                                return None;
                            )?

                            $(
                                Self::alu_spec(oprs, const { X86RegnoR::from_bits($alu_pos) }, mode)
                            )?
                        }
                    )*

                }
            }
        }

    };
}

x86_instructions! {
    /// All X86 Opcodes.
    pub enum X86Opcode {
        !prefix
        Lock ("lock") = 0xF0;
        !prefix
        Repnz ("repnz") = 0xF2;
        !prefix
        Repz ("repz") = 0xF3;
        !prefix
        Rep ("rep") = 0xF3;
        !prefix
        Wait ("fwait") = 0x9B;
        !prefix
        BranchNotTaken("ntaken") = 0x2E;
        !prefix
        BranchTaken("taken") = 0x3E;
        Add ("add") = ALU 0;
        Or ("or") = ALU 1;
        Adc ("adc") = ALU 2;
        Sbb ("sbb") = ALU 3;
        And ("and") = ALU 4;
        Sub ("sub") = ALU 5;
        Xor ("xor") = ALU 6;
        Cmp ("cmp") = ALU 7;
        Mov ("mov") {
            [M @ Memory(Some(Byte)) | Register(Byte), R @ Register(Byte)] => 0x88,
            [R @ Register(Word), I(Word) @ Immediate(Word)] => 0xB8,
            [R @ Register(Double), I(Double) @ Immediate(Double)] => 0xB8,
            [R @ Register(Quad), I(Double) @ Immediate(Double)] => 0xB8,
            [M @ Memory(Some(Word)) | Register(Word) | Memory(Some(Double)) | Register(Double) | Memory(Some(Quad)) | Register(Quad), R @ Register(Word) | Register(Double) | Register(Quad)] => 0x89,
            [R @ Register(Word) | Register(Double) | Register(Quad), M @ Memory(Some(Word)) | Register(Word) | Memory(Some(Double)) | Register(Double) | Memory(Some(Quad)) | Register(Quad)] => 0x8B,
        };
        Lea ("lea") {
            [R @ Register(Word), M @  Memory(None)] => 0x8D,
            [R @ Register(Double), M @  Memory(None)] => 0x8D,
            [R @ Register(Quad), M @  Memory(None)] Long => 0x8D,
        };
        Call ("call") {
            [Rel(Word) @ RelAddr(GprSize::Word)] => 0xE8,
            [Rel(Double) @ RelAddr(GprSize::Double)] => 0xE8,
        };
        Jump ("jmp") {
            [Rel(Word) @ RelAddr(GprSize::Word)] => 0xE9,
            [Rel(Double) @ RelAddr(GprSize::Double)] => 0xE9,
        };

        Jcc ("j") + CC{
            [Rel(Byte) @ RelAddr(GprSize::Byte)] => 0x70,
            [Rel(Word) @ RelAddr(GprSize::Word)] => 0x0F80,
            [Rel(Double) @ RelAddr(GprSize::Double)] => 0x0F80,
        };

        Setcc ("set") + CC {
            [M @ Memory(Some(Byte)) | Register(Byte)] => 0x0F90 /0,
        };

        Cmovcc ("cmov") + CC {
            [R @ Register(Word), M @ Register(Word) | Memory(Some(Word))] => 0x0F40,
            [R @ Register(Double), M @ Register(Double) | Memory(Some(Double))] => 0x0F40,
            [R @ Register(Quad), M @ Register(Quad) | Memory(Some(Quad))] => 0x0F40,
        };

        Ud2 ("ud2") {
            [] => 0x0F0B
        };
        Push ("push") osize Long {
            [O @ Register(Word) | Register(Double) | Register(Quad)] => 0x50,
        };
        Pop ("pop") osize Long {
            [O @ Register(Word) | Register(Double) | Register(Quad)] => 0x58,
        };
        Ret ("ret") {
            [] => 0xC3,
            [I(Byte) @ Immediate(X86RegisterClass::Byte)] => 0xC2
        };
        Int3 ("int3") {
            [] => 0xCC
        };
        Int1 ("int1") {
            [] => 0xF1
        };
        IntO ("into") {
            [] => 0xCE
        };
        Int ("int") {
            [I(Byte) @ Immediate(X86RegisterClass::Byte)] => 0xCD,
        };
    }
}

macro_rules! ce {
    [$($expr:expr),*] => {
        const {
            use X86OperandEncoding::*;
            #[allow(unused_imports)]
            use GprSize::*;

            &[$($expr),*] as &[_]
        }
    }
}

impl X86Opcode {
    fn alu_spec<'a>(
        ops: &'a [Operand],
        base: X86RegnoR,
        mode: X86Mode,
    ) -> Option<X86OpcodeSpec<'a>> {
        let (width, encoding) = match ops {
            [Operand::Register(r1), Operand::Register(r2)] => {
                let r1 = r1.downcast::<X86Register>().unwrap();
                let r2 = r2.downcast::<X86Register>().unwrap();

                let width = match (r1.class(), r2.class()) {
                    (
                        X86RegisterClass::Byte | X86RegisterClass::ByteLegacy,
                        X86RegisterClass::Byte | X86RegisterClass::ByteLegacy,
                    ) => GprSize::Byte,
                    (
                        X86RegisterClass::Byte | X86RegisterClass::ByteRex,
                        X86RegisterClass::Byte | X86RegisterClass::ByteRex,
                    ) => GprSize::Byte,
                    (X86RegisterClass::Word, X86RegisterClass::Word) => GprSize::Word,
                    (X86RegisterClass::Double, X86RegisterClass::Double) => GprSize::Double,
                    (X86RegisterClass::Quad, X86RegisterClass::Quad) => GprSize::Quad,
                    _ => return None,
                };

                (width, ce![M, R])
            }
            [Operand::Memory(mem), Operand::Register(r)] => {
                let r = r.downcast::<X86Register>().unwrap();

                let width = match (mem.value_size, r.class()) {
                    (
                        None | Some(1),
                        X86RegisterClass::Byte
                        | X86RegisterClass::ByteLegacy
                        | X86RegisterClass::ByteRex,
                    ) => GprSize::Byte,
                    (None | Some(2), X86RegisterClass::Word) => GprSize::Word,
                    (None | Some(4), X86RegisterClass::Double) => GprSize::Double,
                    (None | Some(8), X86RegisterClass::Quad) => GprSize::Quad,
                    _ => return None,
                };

                (width, ce![M, R])
            }
            [Operand::Register(r), Operand::Memory(mem)] => {
                let r = r.downcast::<X86Register>().unwrap();

                let width = match (mem.value_size, r.class()) {
                    (
                        None | Some(1),
                        X86RegisterClass::Byte
                        | X86RegisterClass::ByteLegacy
                        | X86RegisterClass::ByteRex,
                    ) => GprSize::Byte,
                    (None | Some(2), X86RegisterClass::Word) => GprSize::Word,
                    (None | Some(4), X86RegisterClass::Double) => GprSize::Double,
                    (None | Some(8), X86RegisterClass::Quad) => GprSize::Quad,
                    _ => return None,
                };

                (width, ce![R, M])
            }
            [Operand::Register(r), Operand::Immediate(val)] => {
                let r = r.downcast::<X86Register>().unwrap();

                match ((*val) as i128, r.class(), r.regno()) {
                    (-128..256, X86RegisterClass::Byte | X86RegisterClass::ByteLegacy, 0) => {
                        (GprSize::Byte, ce![Imp, I(Byte)])
                    }
                    (
                        -128..256,
                        X86RegisterClass::Byte
                        | X86RegisterClass::ByteLegacy
                        | X86RegisterClass::ByteRex,
                        _,
                    ) => (GprSize::Byte, ce![M, I(Byte)]),
                    (-32768..65536, X86RegisterClass::Word, 0) => {
                        (GprSize::Word, ce![Imp, I(Word)])
                    }
                    (-2147483648..4294967296, X86RegisterClass::Double, 0) => {
                        (GprSize::Double, ce![Imp, I(Double)])
                    }
                    (-2147483648..4294967296, X86RegisterClass::Quad, 0) => {
                        (GprSize::Quad, ce![Imp, I(Double)])
                    }
                    (-128..128, X86RegisterClass::Word, _) => (GprSize::Word, ce![M, I(Byte)]),
                    (-32768..65536, X86RegisterClass::Word, _) => (GprSize::Word, ce![M, I(Word)]),
                    (-128..128, X86RegisterClass::Double, _) => (GprSize::Double, ce![M, I(Byte)]),
                    (-128..128, X86RegisterClass::Quad, _) => (GprSize::Quad, ce![M, I(Byte)]),
                    (-2147483648..4294967296, X86RegisterClass::Double, _) => {
                        (GprSize::Double, ce![M, I(Double)])
                    }
                    (-2147483648..4294967296, X86RegisterClass::Quad, _) => {
                        (GprSize::Quad, ce![M, I(Double)])
                    }
                    _ => return None,
                }
            }
            [Operand::Memory(m), Operand::Immediate(val)] => {
                let width = GprSize::from_size(m.value_size? as u32);

                match ((*val) as i128, width) {
                    (-128..256, GprSize::Byte) => (GprSize::Byte, ce![M, I(Byte)]),
                    (-128..128, GprSize::Word) => (GprSize::Word, ce![M, I(Byte)]),
                    (-32768..65536, GprSize::Word) => (GprSize::Word, ce![M, I(Word)]),
                    (-128..128, GprSize::Double) => (GprSize::Double, ce![M, I(Byte)]),
                    (-2147483648..4294967296, GprSize::Double) => {
                        (GprSize::Double, ce![M, I(Double)])
                    }
                    (-128..128, GprSize::Quad) => (GprSize::Quad, ce![M, I(Byte)]),
                    (-2147483648..4294967296, GprSize::Quad) => (GprSize::Quad, ce![M, I(Double)]),
                    _ => return None,
                }
            }
            [
                Operand::Register(rd),
                Operand::Register(rsrc1),
                Operand::Register(rsrc2),
            ] => {
                let rd = rd.downcast::<X86Register>().unwrap();
                let rsrc1 = rsrc1.downcast::<X86Register>().unwrap();
                let rsrc2 = rsrc2.downcast::<X86Register>().unwrap();

                let width = match (rd.class(), rsrc1.class(), rsrc2.class()) {
                    (
                        X86RegisterClass::Byte | X86RegisterClass::ByteRex,
                        X86RegisterClass::Byte | X86RegisterClass::ByteRex,
                        X86RegisterClass::Byte | X86RegisterClass::ByteRex,
                    ) => GprSize::Byte,
                    (X86RegisterClass::Word, X86RegisterClass::Word, X86RegisterClass::Word) => {
                        GprSize::Word
                    }
                    (
                        X86RegisterClass::Double,
                        X86RegisterClass::Double,
                        X86RegisterClass::Double,
                    ) => GprSize::Double,
                    (X86RegisterClass::Quad, X86RegisterClass::Quad, X86RegisterClass::Quad) => {
                        GprSize::Quad
                    }
                    _ => return None,
                };

                (width, ce![V, M, R])
            }
            [
                Operand::Register(rd),
                Operand::Memory(m),
                Operand::Register(rsrc2),
            ] => {
                let rd = rd.downcast::<X86Register>().unwrap();
                let rsrc2 = rsrc2.downcast::<X86Register>().unwrap();

                let width = match (rd.class(), m.value_size, rsrc2.class()) {
                    (
                        X86RegisterClass::Byte | X86RegisterClass::ByteRex,
                        None | Some(1),
                        X86RegisterClass::Byte | X86RegisterClass::ByteRex,
                    ) => GprSize::Byte,
                    (X86RegisterClass::Word, None | Some(2), X86RegisterClass::Word) => {
                        GprSize::Word
                    }
                    (X86RegisterClass::Double, None | Some(4), X86RegisterClass::Double) => {
                        GprSize::Double
                    }
                    (X86RegisterClass::Quad, None | Some(8), X86RegisterClass::Quad) => {
                        GprSize::Quad
                    }
                    _ => return None,
                };

                (width, ce![V, M, R])
            }
            [
                Operand::Register(rd),
                Operand::Register(rsrc2),
                Operand::Memory(m),
            ] => {
                let rd = rd.downcast::<X86Register>().unwrap();
                let rsrc2 = rsrc2.downcast::<X86Register>().unwrap();

                let width = match (rd.class(), m.value_size, rsrc2.class()) {
                    (
                        X86RegisterClass::Byte | X86RegisterClass::ByteRex,
                        None | Some(1),
                        X86RegisterClass::Byte | X86RegisterClass::ByteRex,
                    ) => GprSize::Byte,
                    (X86RegisterClass::Word, None | Some(2), X86RegisterClass::Word) => {
                        GprSize::Word
                    }
                    (X86RegisterClass::Double, None | Some(4), X86RegisterClass::Double) => {
                        GprSize::Double
                    }
                    (X86RegisterClass::Quad, None | Some(8), X86RegisterClass::Quad) => {
                        GprSize::Quad
                    }
                    _ => return None,
                };

                (width, ce![V, R, M])
            }

            [
                Operand::Register(rd),
                Operand::Register(rs),
                Operand::Immediate(val),
            ] => {
                let rd = rd.downcast::<X86Register>().unwrap();
                let rs = rs.downcast::<X86Register>().unwrap();

                match ((*val) as i128, rd.class(), rs.class()) {
                    (
                        -128..256,
                        X86RegisterClass::Byte | X86RegisterClass::ByteRex,
                        X86RegisterClass::Byte | X86RegisterClass::ByteRex,
                    ) => (GprSize::Byte, ce![V, M, I(Byte)]),
                    (-128..128, X86RegisterClass::Word, X86RegisterClass::Word) => {
                        (GprSize::Word, ce![M, I(Byte)])
                    }
                    (-32768..65536, X86RegisterClass::Word, X86RegisterClass::Word) => {
                        (GprSize::Word, ce![M, I(Word)])
                    }
                    (-128..128, X86RegisterClass::Double, X86RegisterClass::Double) => {
                        (GprSize::Double, ce![M, I(Byte)])
                    }
                    (
                        -2147483648..4294967296,
                        X86RegisterClass::Double,
                        X86RegisterClass::Double,
                    ) => (GprSize::Double, ce![V, M, I(Double)]),
                    (-128..128, X86RegisterClass::Quad, X86RegisterClass::Quad) => {
                        (GprSize::Quad, ce![M, I(Byte)])
                    }
                    (-2147483648..4294967296, X86RegisterClass::Quad, X86RegisterClass::Quad) => {
                        (GprSize::Quad, ce![V, M, I(Double)])
                    }
                    _ => return None,
                }
            }
            [
                Operand::Register(rd),
                Operand::Memory(m),
                Operand::Immediate(val),
            ] => {
                let rd = rd.downcast::<X86Register>().unwrap();

                match ((*val) as i128, rd.class(), m.value_size) {
                    (
                        -128..256,
                        X86RegisterClass::Byte | X86RegisterClass::ByteRex,
                        None | Some(1),
                    ) => (GprSize::Byte, ce![V, M, I(Byte)]),
                    (-128..128, X86RegisterClass::Word, None | Some(2)) => {
                        (GprSize::Word, ce![M, I(Byte)])
                    }
                    (-32768..65536, X86RegisterClass::Word, None | Some(2)) => {
                        (GprSize::Word, ce![M, I(Word)])
                    }
                    (-128..128, X86RegisterClass::Double, None | Some(4)) => {
                        (GprSize::Double, ce![M, I(Byte)])
                    }
                    (-2147483648..4294967296, X86RegisterClass::Double, None | Some(4)) => {
                        (GprSize::Double, ce![V, M, I(Double)])
                    }
                    (-128..128, X86RegisterClass::Quad, None | Some(8)) => {
                        (GprSize::Quad, ce![M, I(Byte)])
                    }
                    (-2147483648..4294967296, X86RegisterClass::Quad, None | Some(8)) => {
                        (GprSize::Quad, ce![V, M, I(Double)])
                    }
                    _ => return None,
                }
            }
            _ => return None,
        };

        let (encoding_prefixes, rest) = match encoding {
            [X86OperandEncoding::V, rest @ ..] => {
                if mode == X86Mode::Long {
                    (
                        const {
                            &[X86EncodingPrefix::Evex {
                                evex_kind: X86EvexEncodingKind::LegacyPromoted { nf: false },
                            }] as &[_]
                        },
                        rest,
                    )
                } else {
                    return None;
                }
            }
            rest @ [_, _] => {
                if mode == X86Mode::Long {
                    (
                        const {
                            &[
                                X86EncodingPrefix::Default,
                                X86EncodingPrefix::Evex {
                                    evex_kind: X86EvexEncodingKind::LegacyPromoted { nf: false },
                                },
                            ] as &[_]
                        },
                        rest,
                    )
                } else {
                    (const { &[X86EncodingPrefix::Default] as &[_] }, rest)
                }
            }
            _ => unreachable!(),
        };

        let base_opc = base.get() * 8;

        let (opc, openc) = match (width, rest) {
            (GprSize::Byte, [X86OperandEncoding::M, X86OperandEncoding::R]) => (base_opc + 0, None),
            (
                GprSize::Word | GprSize::Double | GprSize::Quad,
                [X86OperandEncoding::M, X86OperandEncoding::R],
            ) => (base_opc + 1, None),
            (GprSize::Byte, [X86OperandEncoding::R, X86OperandEncoding::M]) => (base_opc + 2, None),
            (
                GprSize::Word | GprSize::Double | GprSize::Quad,
                [X86OperandEncoding::R, X86OperandEncoding::M],
            ) => (base_opc + 3, None),
            (GprSize::Byte, [X86OperandEncoding::Imp, X86OperandEncoding::I(_)]) => {
                (base_opc + 4, None)
            }
            (
                GprSize::Word | GprSize::Double | GprSize::Quad,
                [X86OperandEncoding::Imp, X86OperandEncoding::I(_)],
            ) => (base_opc + 5, None),
            (GprSize::Byte, [X86OperandEncoding::M, X86OperandEncoding::I(_)]) => {
                (0x80, Some(base))
            }
            (
                GprSize::Word | GprSize::Double | GprSize::Quad,
                [X86OperandEncoding::M, X86OperandEncoding::I(GprSize::Byte)],
            ) => (0x83, Some(base)),
            (
                GprSize::Word | GprSize::Double | GprSize::Quad,
                [X86OperandEncoding::M, X86OperandEncoding::I(_)],
            ) => (0x81, Some(base)),
            _ => unreachable!(),
        };

        let allowed_prefixes = match ops {
            [Operand::Memory(_), _] => const { &[X86Opcode::Lock] as &[_] },
            _ => const { &[] as &[_] },
        };

        Some(X86OpcodeSpec {
            op_enc: encoding,
            ops,
            encoding_prefixes,
            op_ext: openc,
            opcode: opc as u32,
            op_size: Some(width),
            def_op_size: mode.default_op_size(),
            addr_size: None,
            force_xmm_size: None,
            allowed_prefixes,
        })
    }

    pub fn encode(instr: &Instruction, gmode: X86Mode) -> X86Instruction {
        let mode = instr
            .mode_override()
            .and_then(MachineMode::downcast)
            .unwrap_or(gmode);

        let opcode = instr.opcode_as::<Self>().unwrap();
        let oprs = instr.operands();

        let Some(op) = opcode.spec(oprs, mode) else {
            panic!(
                "Cannot encode {} in {mode}",
                PrettyPrinter(instr, &X86, MachineMode::new(mode))
            );
        };

        let [sse_prefix, escape0, escape1, opcode] = op.opcode.to_be_bytes();

        let val = u16::from_be_bytes([escape0, escape1]);

        let map: X86Map = unsafe { core::mem::transmute(val) };

        let sse_prefix: Option<SsePrefix> = if sse_prefix != 0 {
            Some(unsafe { core::mem::transmute(sse_prefix) })
        } else {
            None
        };

        let mut leg_prefix = None;
        let mut seg_override = None;

        for prefix in instr.prefixes() {
            let prefix: X86Opcode = prefix.downcast().unwrap();

            if !op.allowed_prefixes.contains(&prefix) {
                panic!(
                    "Prefix {} is not allowed on this instruction",
                    prefix.name()
                );
            }

            match prefix {
                X86Opcode::Lock => {
                    leg_prefix.insert(LegacyPrefix::Lock);
                }
                X86Opcode::Repnz => {
                    leg_prefix.insert(LegacyPrefix::Repnz);
                }
                X86Opcode::Repz => {
                    leg_prefix.insert(LegacyPrefix::Repz);
                }
                X86Opcode::Rep => {
                    leg_prefix.insert(LegacyPrefix::Repz);
                } // Repz/0xF3 is interpreted as REP on some instructions
                X86Opcode::Wait => {
                    leg_prefix.insert(LegacyPrefix::FWait);
                }
                X86Opcode::BranchNotTaken => {
                    seg_override.insert(SegmentOverride::BRANCH_NOT_TAKEN);
                }
                X86Opcode::BranchTaken => {
                    seg_override.insert(SegmentOverride::BRANCH_TAKEN);
                }
                _ => unreachable!("Not a prefix"),
            }
        }

        let mut imm = None;
        let mut imm_sym = None;

        let mut rex = Rex::new();
        let mut reg = None;
        let mut rm = None;
        let mut xmm_sz = None;

        let force_xmm_sz = op.force_xmm_size;

        let mut op_size = op.op_size.or_else(|| {
            let mut op_sz = None;
            for op in op.ops {
                match op {
                    Operand::Register(register) => {
                        let Some(class) = register.downcast::<X86Register>().unwrap().gpr_size()
                        else {
                            continue;
                        };

                        if let Some(sz) = op_sz {
                            if sz != class {
                                panic!("Cannot encode instruction with different operand sizes");
                            }
                        } else {
                            op_sz = Some(class);
                        }
                    }
                    Operand::Memory(mem) => {
                        let class = match mem.value_size {
                            Some(1) => GprSize::Byte,
                            Some(2) => GprSize::Word,
                            Some(4) => GprSize::Double,
                            Some(8) => GprSize::Quad,
                            Some(v @ (16 | 32 | 64)) => {
                                let xsz = match v {
                                    16 => XmmSize::Xmm,
                                    32 => XmmSize::Ymm,
                                    64 => XmmSize::Zmm,
                                    _ => unreachable!(),
                                };
                                if let Some(xmms) = xmm_sz {
                                    if xsz == xmms {
                                        panic!("Cannot encode instruction with different xmm sizes")
                                    } else if force_xmm_sz.is_none() {
                                        xmm_sz = Some(xsz);
                                    }
                                }

                                continue;
                            }
                            _ => continue,
                        };

                        if let Some(sz) = op_sz {
                            if sz != class {
                                panic!("Cannot encode instruction with different operand sizes");
                            }
                        } else {
                            op_sz = Some(class);
                        }
                    }
                    _ => {}
                }
            }

            op_sz
        });

        let mut addr_size = op.addr_size;

        let mut vec = None;

        let mut opreg = None;

        let mut is4_reg = None;

        let mut kreg = None;

        let mut is_vsib = false;

        let mut use_byte_legacy = false;

        let mut rm_is_gpr = false;

        let mut mask_zero = false;

        if let Some(ext) = op.op_ext {
            reg = Some(ext);
        }

        for (op, enc) in op.ops.iter().zip(op.op_enc) {
            match enc {
                X86OperandEncoding::Imp => {}
                X86OperandEncoding::ImpMemSrc => match op {
                    Operand::Memory(MemoryOperand {
                        addr:
                            Address {
                                base: Some(reg),
                                index: None,
                                segment,
                                disp: None,
                                sym: None,
                                rel: false,
                                scale,
                            },
                        ..
                    }) => {
                        if scale.get() != 1 {
                            panic!("Cannot index this memory operand")
                        }

                        match segment.and_then(Register::downcast::<X86Register>) {
                            Some(r) => seg_override = Some(SegmentOverride::from_sreg(r)),
                            None => {}
                        }

                        let asize = match reg.downcast::<X86Register>().unwrap() {
                            X86Register::Word(GprName::SI_REGNO) => GprSize::Word,
                            X86Register::Double(GprName::SI_REGNO) => GprSize::Double,
                            X86Register::Quad(GprName::SI_REGNO) => GprSize::Quad,
                            r => panic!("Cannot refer to {r} in this instruction"),
                        };

                        if let Some(addr_size) = addr_size {
                            if addr_size != asize {
                                panic!("Mixing address sizes in string instruction")
                            }
                        } else {
                            addr_size = Some(asize);
                        }
                    }
                    _ => unreachable!("Illegal operand for instruction"),
                },
                X86OperandEncoding::ImpMemDest => match op {
                    Operand::Memory(MemoryOperand {
                        addr:
                            Address {
                                base: Some(reg),
                                index: None,
                                segment,
                                disp: None,
                                sym: None,
                                rel: false,
                                scale,
                            },
                        ..
                    }) => {
                        if scale.get() != 1 {
                            panic!("Cannot index this memory operand")
                        }

                        match segment.and_then(Register::downcast::<X86Register>) {
                            Some(X86Register::Segment(0)) | None => {}
                            Some(_) => panic!("Operand cannot have a segment other than es"),
                        }

                        let asize = match reg.downcast::<X86Register>().unwrap() {
                            X86Register::Word(GprName::DI_REGNO) => GprSize::Word,
                            X86Register::Double(GprName::DI_REGNO) => GprSize::Double,
                            X86Register::Quad(GprName::DI_REGNO) => GprSize::Quad,
                            r => panic!("Cannot refer to {r} in this instruction"),
                        };

                        if let Some(addr_size) = addr_size {
                            if addr_size != asize {
                                panic!("Mixing address sizes in string instruction")
                            }
                        } else {
                            addr_size = Some(asize);
                        }
                    }
                    _ => unreachable!("Illegal operand for instruction"),
                },
                X86OperandEncoding::Rel(sz) => match op {
                    Operand::Immediate(val) => imm = Some((*val as i64, sz.bits())),
                    Operand::RelSymbol(reloc_sym, disp) => {
                        imm_sym = Some(*reloc_sym);
                        imm = Some((disp.map_or(0, NonZero::get), sz.bits()));
                    }
                    _ => todo!("illegal"),
                },
                X86OperandEncoding::Moff64 => todo!(),
                X86OperandEncoding::AbsPtr(gpr_size) => todo!(),
                X86OperandEncoding::Abs(gpr_size) | X86OperandEncoding::I(gpr_size) => match op {
                    Operand::Immediate(val) => imm = Some((*val as i64, gpr_size.bits())),
                    Operand::AbsSymbol(reloc_sym, disp) => {
                        imm_sym = Some(*reloc_sym);
                        imm = Some((disp.map_or(0, NonZero::get), gpr_size.bits()));
                    }
                    _ => todo!("illegal"),
                },
                X86OperandEncoding::M => match op {
                    Operand::Register(register) => {
                        let r = register.downcast::<X86Register>().unwrap();

                        if matches!(
                            r.class(),
                            X86RegisterClass::Word
                                | X86RegisterClass::Double
                                | X86RegisterClass::Quad
                                | X86RegisterClass::Byte
                                | X86RegisterClass::ByteRex
                        ) {
                            rm_is_gpr = true;
                        } else if let X86Register::ByteLegacy(0..4) = r {
                            rm_is_gpr = true;
                        } else if let X86Register::ByteLegacy(_) = r {
                            use_byte_legacy = true;
                        }

                        if let X86Register::ByteRex(4..) = r {
                            rex.set_use_misc(true);
                        }

                        rex.set_base(r);

                        rm = Some(Rm::Reg(X86RegnoR::from_register(r)));
                    }
                    Operand::Memory(mem) => {
                        if let Some(reg) = mem.addr.segment {
                            let reg = reg.downcast::<X86Register>().unwrap();
                            seg_override = Some(SegmentOverride::from_sreg(reg));
                        }

                        let disp = Disp {
                            sym: mem.addr.sym,
                            disp: mem
                                .addr
                                .disp
                                .map_or(0, NonZero::get)
                                .try_into()
                                .expect("Out of range displacement"),
                        };

                        let rdisp = mem.addr.sym.zip(mem.addr.disp).map(|_| disp);

                        rm = Some(
                            match (
                                mem.addr.base.and_then(Register::downcast::<X86Register>),
                                mem.addr.index.and_then(Register::downcast::<X86Register>),
                                mem.addr.scale.get(),
                                mem.addr.rel,
                            ) {
                                (None, None, 1, true) => Rm::Rel(disp),
                                (None, None, 1, false) => Rm::Abs(disp),
                                (
                                    Some(X86Register::Word(base)),
                                    Some(X86Register::Word(index)),
                                    1,
                                    false,
                                ) => {
                                    rm_is_gpr = true;
                                    Rm::IndexLegacy(
                                        GprName::from_regno(base),
                                        GprName::from_regno(index),
                                        rdisp,
                                    )
                                }
                                (
                                    Some(
                                        base @ (X86Register::Word(_)
                                        | X86Register::Double(_)
                                        | X86Register::Quad(_)),
                                    ),
                                    None,
                                    1,
                                    false,
                                ) => {
                                    rm_is_gpr = true;
                                    rex.set_base(base);

                                    Rm::Mem(X86RegnoR::from_register(base), rdisp)
                                }
                                (
                                    Some(base @ (X86Register::Double(_) | X86Register::Quad(_))),
                                    Some(index @ (X86Register::Double(_) | X86Register::Quad(_))),
                                    s @ (1 | 2 | 4 | 8),
                                    false,
                                ) => {
                                    match (base, index) {
                                        (
                                            _,
                                            X86Register::Double(GprName::SP_REGNO)
                                            | X86Register::Quad(GprName::SP_REGNO),
                                        ) => panic!("Cannot index by SP"),
                                        (X86Register::Double(_), X86Register::Double(_))
                                        | (X86Register::Quad(_), X86Register::Quad(_)) => {}
                                        _ => panic!("Cannot mix {base}+{index} in memory operand"),
                                    }

                                    rm_is_gpr = true;

                                    rex.set_base(base);
                                    rex.set_index(index);

                                    let scale = s.trailing_zeros();

                                    let sib = Sib::sib(Scale::from_bits(scale as u8), index, base);

                                    Rm::Sib(sib, rdisp)
                                }

                                (
                                    None,
                                    Some(index @ (X86Register::Double(_) | X86Register::Quad(_))),
                                    s @ (1 | 2 | 4 | 8),
                                    false,
                                ) => {
                                    match (index) {
                                        (X86Register::Double(GprName::SP_REGNO)
                                        | X86Register::Quad(GprName::SP_REGNO)) => {
                                            panic!("Cannot index by SP")
                                        }
                                        _ => {}
                                    }

                                    rex.set_index(index);

                                    let scale = s.trailing_zeros();

                                    let sib = Sib::index_only(Scale::from_bits(scale as u8), index);

                                    rm_is_gpr = true;

                                    Rm::Sib(sib, rdisp)
                                }

                                (
                                    Some(base @ (X86Register::Double(_) | X86Register::Quad(_))),
                                    Some(
                                        index @ (X86Register::Xmm(_)
                                        | X86Register::Ymm(_)
                                        | X86Register::Zmm(_)),
                                    ),
                                    s @ (1 | 2 | 4 | 8),
                                    false,
                                ) => {
                                    let sz = index.xmm_size().unwrap();

                                    if Some(sz) != xmm_sz.or(force_xmm_sz) {
                                        panic!("Cannot mix vsib sizes");
                                    }

                                    rex.set_base(base);
                                    rex.set_index(index);

                                    rm_is_gpr = true;
                                    is_vsib = true;

                                    let scale = s.trailing_zeros();

                                    let sib = Sib::vsib(Scale::from_bits(scale as u8), index, base);

                                    Rm::Sib(sib, rdisp)
                                }

                                (
                                    None,
                                    Some(
                                        index @ (X86Register::Xmm(_)
                                        | X86Register::Ymm(_)
                                        | X86Register::Zmm(_)),
                                    ),
                                    s @ (1 | 2 | 4 | 8),
                                    false,
                                ) => {
                                    let sz = index.xmm_size().unwrap();

                                    if Some(sz) != xmm_sz.or(force_xmm_sz) {
                                        panic!("Cannot mix vsib sizes");
                                    }
                                    rex.set_index(index);

                                    let scale = s.trailing_zeros();

                                    let sib =
                                        Sib::vindex_only(Scale::from_bits(scale as u8), index);

                                    rm_is_gpr = true;
                                    is_vsib = true;

                                    Rm::Sib(sib, rdisp)
                                }
                                _ => panic!("Invalid register operand"),
                            },
                        );
                    }
                    _ => panic!("Invalid operand for instruction"),
                },
                X86OperandEncoding::R => match op {
                    Operand::Register(register) => {
                        let r = register.downcast::<X86Register>().unwrap();

                        rex.set_reg(r);

                        reg = Some(X86RegnoR::from_register(r));
                    }
                    _ => panic!("Invalid operand for instruction"),
                },
                X86OperandEncoding::O => match op {
                    Operand::Register(register) => {
                        let r = register.downcast::<X86Register>().unwrap();

                        rex.set_base(r);

                        opreg = Some(X86RegnoR::from_register(r));
                    }
                    _ => panic!("Invalid operand for instruction"),
                },
                X86OperandEncoding::Im4 => match op {
                    Operand::Register(register) => {
                        let r = register.downcast::<X86Register>().unwrap();

                        is4_reg = Some(X86RegnoV::from_register(r));
                    }
                    _ => panic!("Invalid operand for instruction"),
                },
                X86OperandEncoding::V => match op {
                    Operand::Register(register) => {
                        let r = register.downcast::<X86Register>().unwrap();

                        vec = Some(X86RegnoV::from_register(r));
                    }
                    _ => panic!("Invalid operand for instruction"),
                },
                X86OperandEncoding::K => match op {
                    Operand::Register(register) => {
                        let r = register.downcast::<X86Register>().unwrap();

                        if r.regno() >= 8 {
                            panic!("Cannot encode >8 registers in k field")
                        }

                        kreg = Some(X86RegnoR::from_register(r));
                    }
                    _ => panic!("Invalid operand for instruction"),
                },
            }
        }

        let rrex = if rex.need_rex() { Some(rex) } else { None };

        let modrm = rm.map(|rm| ModRM {
            rex: rrex,
            reg: reg.unwrap_or(X86RegnoR::new(0)),
            rm,
        });

        let ops = 'a: {
            for pfx in op.encoding_prefixes {
                break 'a match (
                    pfx,
                    rex.is_rex2(),
                    vec,
                    modrm,
                    opreg,
                    is4_reg,
                    kreg,
                    is_vsib,
                ) {
                    (X86EncodingPrefix::Default, _, None, None, None, None, None, false) => {
                        X86OpEncoding::None
                    }
                    (X86EncodingPrefix::Default, _, None, None, Some(opreg), None, None, false) => {
                        X86OpEncoding::OpReg(rex, opreg)
                    }
                    (X86EncodingPrefix::Default, _, None, Some(modrm), None, None, None, false) => {
                        X86OpEncoding::ModRM(modrm)
                    }
                    (
                        X86EncodingPrefix::Vex { w },
                        false,
                        vreg,
                        Some(mut modrm),
                        None,
                        None,
                        None,
                        _,
                    ) => {
                        if let Some(vreg) = vreg {
                            if vreg.get() > 15 {
                                continue;
                            }
                        }
                        modrm.rex.get_or_insert_with(Rex::new).set_W(*w);
                        X86OpEncoding::Vex(xmm_sz.unwrap_or(XmmSize::Xmm), vreg, modrm)
                    }
                    (
                        X86EncodingPrefix::Vex { w },
                        false,
                        Some(vreg),
                        Some(mut modrm),
                        None,
                        Some(is4_reg),
                        None,
                        _,
                    ) => {
                        if vreg.get() > 15 {
                            continue;
                        }
                        modrm.rex.get_or_insert_with(Rex::new).set_W(*w);
                        X86OpEncoding::VexIs4(xmm_sz.unwrap_or(XmmSize::Xmm), vreg, is4_reg, modrm)
                    }
                    (
                        X86EncodingPrefix::Evex { evex_kind },
                        _,
                        vec,
                        Some(mut modrm),
                        None,
                        None,
                        kreg,
                        is_vsib,
                    ) => {
                        let rex = modrm.rex.get_or_insert_with(Rex::new);

                        if use_byte_legacy {}

                        let evex = match (evex_kind, is_vsib) {
                            (X86EvexEncodingKind::Avx512 { w, b }, false) => {
                                rex.set_W(*w);

                                EvexExtra::Avx512 {
                                    width: xmm_sz.unwrap_or(XmmSize::Xmm),
                                    k: kreg.unwrap_or(const { X86RegnoR::new(0) }),
                                    z: mask_zero,
                                    b: *b,
                                    vec,
                                }
                            }
                            (X86EvexEncodingKind::Avx512 { w, b }, true) => {
                                if vec.is_some() {
                                    panic!("Cannot encode a V operand for a VSIB instruciton")
                                }
                                rex.set_W(*w);

                                EvexExtra::EvexVidx {
                                    width: xmm_sz.unwrap_or(XmmSize::Xmm),
                                    k: kreg.unwrap_or(const { X86RegnoR::new(0) }),
                                    z: mask_zero,
                                    b: *b,
                                }
                            }
                            (X86EvexEncodingKind::VexPromoted { w, nf }, false) => {
                                rex.set_W(*w);

                                EvexExtra::ExtVex {
                                    width: xmm_sz.unwrap_or(XmmSize::Xmm),
                                    nf: *nf,
                                    vec,
                                }
                            }
                            (X86EvexEncodingKind::LegacyPromoted { nf }, false) => {
                                EvexExtra::ExtLegacy { nf: *nf, ndd: vec }
                            }
                            _ => panic!("Cannot encode vsib for this instruction"),
                        };

                        X86OpEncoding::Evex(evex, modrm)
                    }
                    _ => continue,
                };
            }
            unreachable!()
        };

        X86Instruction {
            mode,
            legacy_prefix: leg_prefix,
            sprefix: seg_override,
            op_size: op.op_size.or(op_size),
            default_op_size: Some(op.def_op_size),
            addr_size: addr_size.unwrap_or_else(|| mode.largest_gpr()),
            map,
            sse_prefix,
            opcode,
            ops: ops,
            imm: imm,
            immsym: imm_sym,
        }
    }
}

def_features! {
    pub enum X86TargetFeature {
        X87 "x87",
        Fsgs "fsgs",
        Cmpxchg "cmpxchg" | "cx",
        Cpuid "cpuid",
        Cmpxchg8b "cmpxchg8b" | "cx8",
        Sysenter "sysenter",
        Cmov "cmov",
        Clfsh "clfsh",
        Mmx "mmx",
        Fxsr "fxsr",
        Sse "sse",
        Sse2 "sse2",
        Sse3 "sse3",
        PclmulQdq "pclmulqdq",
        Monitor "monitor",
        Vmx "vmx",
        Ssse3 "ssse3",
        Fma "fma",
        Cmpxchg16b "cmpxchg16b" | "cx16",
        Sahf "sahf",
        Sse4_1 "sse4.1",
        Sse4_2 "sse4.2",
        Sse4 "sse4",
        Movbe "movbe",
        Popcnt "popcnt",
        Aes "aes",
        Xsave "xsave",
        Avx "avx",
        F16c "f16c",
        Rdrand "rdrand",
        PrefetchWt1 "prefetchwt1",

        FsgsBase "fsgsbase",
        Bmi1 "bmi1",
        Avx2 "avx2",
        Bmi2 "bmi2",
        Erms "erms",
        Rtm "rtm",
        Avx512f "avx512f",
        Avx512dq "avx512dq",
        Rdseed "rdseed",
        Adx "adx",
        Avx512Ifma "avx512ifma",
        ClflushOpt "clflushopt",
        Clwb "clwb",
        Avx512Pf "avx512pf",
        Avx512Er "avx512er",
        Avx512Cd "avx512cd",
        Sha "sha",
        Avx512Bw "avx512bw",
        Avx512Vl "avx512vl",

        Mwait "mwait",
        Syscall "syscall",
        MmxExt "mmxext",
        Rdtscp "rdtscp",
        ThreeDNow "3dnow",
        ThreeDNowExt "3dnowext",
        Lahf "lahf",
        Svm "svm",
        Abm "abm",
        ThreeDNowPrefetc "3dnowprefetch",
        Xop "xop",
        Fma4 "fma4",
        MonitorX "monitorx",
        Sse4a "sse4a",

        Avx512Vbmi "avx512vmbi",
        Waitpkg "waitpkg",
        Avx512Vbmi2 "avx512vbmi2",
        Gfni "gfni",
        Vaes "vaes",
        Vpclmulqdq "vpclmulqdq",
        Avx512Vnni "avx512vnni",
        Avx512BitAlg "avx512bitalg",
        Avx512Vpopcntdq "avx512vpopcntdq",
        Kl "kl",
        WideKl "widekl",
        Movdiri "movdiri",
        Movdir64b "movdir64b",
        Avx512VnniW "avx512vnniw",
        Avx512Fmaps "avx512fmaps",
        Fsrm "fsrm",
        Avx512Vp2Intersect "avx512vp2intersect",
        Serialize "serialize",
        AmxBf16 "amx-bf16",
        Avx512fp16 "avx512fp16",
        AmxTile "amx-tile",
        AmxInt8 "amx-int8",

        XsaveOpt "xsaveopt",
        XsaveC "xsavec",
        XgetbvEcx1 "xgetbv_ecx1",
        Xss "xss",
        Xfd "xfd",

        Sha512 "sha512",
        Sm3 "sm3",
        Sm4 "sm4",
        RaoInt "rao-int",
        AvxVnni "avxvnni",
        Avx512Bf16 "avx512bf16",
        CmpCcxAdd "cmpccxadd",
        Fzrm "fzrm",
        Fsrs "fsrs",
        Rsrcs "rsrcs",
        AmxFp16 "amx-fp16",
        AvxIfma "avxifma",
        Lam "lam",
        MovRs "movrs",
        AvxVnniInt8 "avxvnniint8",
        AvxNeConvert "avxneconvert",
        AmxComplex "amx-complex",
        AvxVnniInt16 "avxvnniint16",
        Avx10 "avx10",
        ApxF "apx-f",

        Avx10Vpmm "avx10-vpmm",
        Avx10VnniInt "avx10vnniint",

    }
}

/// [`Machine`][crate::mach::Machine] and [`Compiler`][crate::compiler::Compiler] for x86
pub struct X86;

impl MachineSpec for X86 {
    type MachineMode = X86Mode;
    type Opcode = X86Opcode;
    type Register = X86Register;

    const MACH_MODES: &[MachineMode] = as_id_array!(X86Mode::ALL_MODES => MachineMode);
    const REGISTERS: &[Register] = as_id_array!(X86Register::ALL_REGISTERS => Register);
    const OPCODES: &[Opcode] = as_id_array!(X86Opcode::ALL_OPCODES => Opcode);

    type TargetFeature = X86TargetFeature;

    fn name(&self) -> &'static str {
        "x86"
    }

    fn pretty_print_size(&self, size: usize) -> Option<&'static str> {
        match size {
            1 => Some("byte"),
            2 => Some("word"),
            4 => Some("dword"),
            8 => Some("qword"),
            10 => Some("tbyte"),
            16 => Some("xmmword"),
            32 => Some("ymmword"),
            64 => Some("zmmword"),
            1024 => Some("tmmword"),
            _ => None,
        }
    }

    #[cfg(feature = "xva")]
    fn as_compiler(&self) -> Option<CompilerWrapper<'_, X86>> {
        use crate::mach::CompilerWrapper;

        CompilerWrapper::from_spec(self)
    }

    fn as_encoder(&self) -> Option<&dyn crate::file::Encoder> {
        Some(self)
    }
}

#[cfg(feature = "xva")]
impl X86 {
    fn opcode_for_expr(
        &self,
        dest: X86Register,
        dest2: Option<X86Register>,
        expr: &XvaOpcode,
    ) -> Option<X86Opcode> {
        match expr {
            XvaOpcode::ZeroInit => match dest {
                X86Register::Byte(_)
                | X86Register::ByteLegacy(_)
                | X86Register::ByteRex(_)
                | X86Register::Word(_)
                | X86Register::Double(_)
                | X86Register::Quad(_) => Some(X86Opcode::Xor),

                X86Register::Mmx(_) => todo!(),
                X86Register::Xmm(_) => todo!(),
                X86Register::Ymm(_) => todo!(),
                X86Register::Zmm(_) => todo!(),
                X86Register::Tmm(_) => todo!(),
                X86Register::Kreg(_) => todo!(),
                X86Register::St(_) => todo!(),
                X86Register::Segment(_)
                | X86Register::Control(_)
                | X86Register::Debug(_)
                | X86Register::ExtControl(_)
                | X86Register::X87SysReg(_)
                | X86Register::SseSysReg(_)
                | X86Register::SegmentBase(_)
                | X86Register::Flags(_) => {
                    panic!("Cannot support zeroinit of these registers")
                }
            },

            XvaOpcode::Uninit => None,
            XvaOpcode::Const(val) => match val {
                crate::xva::XvaConst::Bits(_) => Some(X86Opcode::Mov),
                crate::xva::XvaConst::Label(_) | crate::xva::XvaConst::Global(_, _) => {
                    Some(X86Opcode::Lea)
                }
            },
            XvaOpcode::Move(src) => {
                let XvaRegister::Physical(preg) = *src else {
                    panic!("Encountered virtual register in preg")
                };

                match dest {
                    X86Register::Byte(_)
                    | X86Register::ByteLegacy(_)
                    | X86Register::ByteRex(_)
                    | X86Register::Word(_)
                    | X86Register::Double(_)
                    | X86Register::Quad(_)
                    | X86Register::Control(_)
                    | X86Register::Debug(_)
                    | X86Register::Segment(_) => Some(X86Opcode::Mov),
                    X86Register::SegmentBase(_) => todo!("fsgsbase"),
                    X86Register::St(_) => todo!("st"),
                    X86Register::Mmx(_) => todo!("mmx"),
                    X86Register::Xmm(_) => todo!("xmm"),
                    X86Register::Ymm(_) => todo!("ymm"),
                    X86Register::Zmm(_) => todo!("zmm"),
                    X86Register::Tmm(_) => todo!("tmm"),
                    X86Register::Kreg(_) => todo!("kreg"),
                    X86Register::ExtControl(_) => todo!("xcr"),
                    X86Register::X87SysReg(_) | X86Register::SseSysReg(_) => {
                        panic!("Cannot move to a fsw/fcw/ftw/mxcsr (need to use read)")
                    }
                    X86Register::Flags(_) => panic!("Cannot move to flags register"),
                }
            }
            XvaOpcode::ComputeAddr { base, size, index } => todo!(),
            XvaOpcode::GetFrameAddr(_) => todo!(),
            XvaOpcode::BinaryOp { op, left, right } => match (*op, dest) {
                (
                    BinaryOp::Add,
                    X86Register::Byte(_)
                    | X86Register::ByteLegacy(_)
                    | X86Register::ByteRex(_)
                    | X86Register::Word(_)
                    | X86Register::Double(_)
                    | X86Register::Quad(_),
                ) => Some(X86Opcode::Add),
                (
                    BinaryOp::Sub,
                    X86Register::Byte(_)
                    | X86Register::ByteLegacy(_)
                    | X86Register::ByteRex(_)
                    | X86Register::Word(_)
                    | X86Register::Double(_)
                    | X86Register::Quad(_),
                ) => Some(X86Opcode::Sub),
                (
                    BinaryOp::And,
                    X86Register::Byte(_)
                    | X86Register::ByteLegacy(_)
                    | X86Register::ByteRex(_)
                    | X86Register::Word(_)
                    | X86Register::Double(_)
                    | X86Register::Quad(_),
                ) => Some(X86Opcode::And),
                (
                    BinaryOp::Or,
                    X86Register::Byte(_)
                    | X86Register::ByteLegacy(_)
                    | X86Register::ByteRex(_)
                    | X86Register::Word(_)
                    | X86Register::Double(_)
                    | X86Register::Quad(_),
                ) => Some(X86Opcode::Or),
                (
                    BinaryOp::Xor,
                    X86Register::Byte(_)
                    | X86Register::ByteLegacy(_)
                    | X86Register::ByteRex(_)
                    | X86Register::Word(_)
                    | X86Register::Double(_)
                    | X86Register::Quad(_),
                ) => Some(X86Opcode::Xor),
                _ => todo!("Combination"),
            },
            XvaOpcode::CheckedBinaryOp {
                op,
                mode,
                left,
                right,
            } => todo!(),
            XvaOpcode::UnaryOp { op, left } => todo!(),
            XvaOpcode::Read(xva_operand) => todo!(),
            XvaOpcode::UMul { left, right } => todo!(),
            XvaOpcode::SMul { left, right } => todo!(),
        }
    }

    fn cmp_to_cc(cmp: Comparison) -> ConditionCode {
        match cmp {
            Comparison::Equal => ConditionCode::Zero,
            Comparison::NotEqual => ConditionCode::NotZero,
            Comparison::SignedLt => ConditionCode::Less,
            Comparison::UnsignedLt => ConditionCode::Carry,
            Comparison::SignedGt => ConditionCode::Greater,
            Comparison::UnsignedGt => ConditionCode::Above,
            Comparison::SignedLe => ConditionCode::LessEqual,
            Comparison::UnsignedLe => ConditionCode::BelowEqual,
            Comparison::SignedGe => ConditionCode::GreaterEqual,
            Comparison::UnsignedGe => ConditionCode::NotCarry,
        }
    }
}

#[cfg(feature = "xva")]
impl CompilerSpec for X86 {
    type Machine = Self;

    fn available_registers(
        &self,
        context: &crate::compiler::CompilerContext,
        mode: Self::MachineMode,
        cat: crate::xva::XvaCategory,
        size: u32,
    ) -> Option<&[Register]> {
        None
    }

    fn promote_size(
        &self,
        context: &crate::compiler::CompilerContext,
        mode: X86Mode,
        cat: XvaCategory,
        size: u32,
    ) -> Option<u32> {
        match (cat, size) {
            (XvaCategory::Int, size @ ..=8) => {
                if size > mode.largest_gpr().size() {
                    None
                } else {
                    Some(size.next_power_of_two())
                }
            }
            (XvaCategory::Float, size @ (4 | 8)) => {
                if context.target_features.contains("sse") {
                    Some(size)
                } else {
                    Some(10)
                }
            }
            (XvaCategory::Float, 10) => Some(10),
            (XvaCategory::Float, size) => Some(size.next_power_of_two()), // Must be promoted to an sse register, which may error
            (
                XvaCategory::VectorAny | XvaCategory::VectorFloat | XvaCategory::VectorInt,
                size @ ..=64,
            ) => Some(size.next_power_of_two()),
            (XvaCategory::Condition, 1) => Some(1),
            _ => None,
        }
    }

    fn lower_mce(
        &self,
        stmt: &mut XvaStatement,
        mode: X86Mode,
        context: &CompilerContext,
        features: &FeatureSet,
    ) {
        let instr = match stmt {
            XvaStatement::Expr(xva_expr) => {
                let XvaRegister::Physical(dest) = xva_expr.dest else {
                    panic!("Virtual Register during mce")
                };

                let dest = dest
                    .downcast::<X86Register>()
                    .expect("Non-x86 register encountered");
                let dest2 = xva_expr.dest2.map(|v| {
                    let XvaRegister::Physical(v2) = v else {
                        panic!("Virtual Register during mce")
                    };

                    v2.downcast::<X86Register>()
                        .expect("Non x86-register encountered")
                });

                let Some(opcode) = self.opcode_for_expr(dest, dest2, &xva_expr.op) else {
                    *stmt = XvaStatement::Elaborated(vec![]);
                    return;
                };

                let mut oprs = Vec::with_capacity(2);
                oprs.push(Operand::Register(Register::new(dest)));

                match &xva_expr.op {
                    XvaOpcode::ZeroInit | XvaOpcode::Uninit => {
                        oprs.push(Operand::Register(Register::new(dest)));
                    }
                    XvaOpcode::Const(xva_const) => {
                        oprs.push(xva_const.to_readable(
                            context.local_address_kind,
                            context.global_address_kind,
                            mode.supports_rel_addr(),
                            None,
                        ));
                    }

                    XvaOpcode::Move(reg) => {
                        let XvaRegister::Physical(reg) = *reg else {
                            panic!("Virtual Register during mce")
                        };

                        oprs.push(Operand::Register(reg))
                    }
                    XvaOpcode::ComputeAddr { base, size, index } => todo!(),
                    XvaOpcode::GetFrameAddr(_) => todo!(),
                    XvaOpcode::BinaryOp { op, left, right } => {
                        let XvaRegister::Physical(left) = *left else {
                            panic!("Virtual Register during mce")
                        };

                        if left != Register::new(dest) {
                            oprs.push(Operand::Register(left));
                        }

                        let size = dest.size(mode);

                        match right {
                            crate::xva::XvaOperand::Register(reg) => {
                                let XvaRegister::Physical(reg) = *reg else {
                                    panic!("Virtual Register during mce")
                                };
                                oprs.push(Operand::Register(reg));
                            }
                            crate::xva::XvaOperand::Const(xva_const) => {
                                oprs.push(xva_const.to_readable(
                                    context.local_address_kind,
                                    context.global_address_kind,
                                    mode.supports_rel_addr(),
                                    Some(size as usize),
                                ))
                            }
                            crate::xva::XvaOperand::FrameAddr(_) => todo!(),
                        }
                    }
                    XvaOpcode::CheckedBinaryOp {
                        op,
                        mode,
                        left,
                        right,
                    } => todo!(),
                    XvaOpcode::UnaryOp { op, left } => todo!(),
                    XvaOpcode::Read(xva_operand) => todo!(),
                    XvaOpcode::UMul { left, right } => todo!(),
                    XvaOpcode::SMul { left, right } => todo!(),
                }

                Instruction::new(Opcode::new(opcode), oprs)
            }
            XvaStatement::Write(xva_operand, ty, xva_register) => todo!("write"),
            XvaStatement::Branch(cmp, sym) => match cmp {
                crate::xva::BranchCmp::Compare(cmp, r, op) => {
                    let r = Self::areg(*r);

                    let opr = match op {
                        XvaOperand::Register(r) => Operand::Register(Register::new(Self::areg(*r))),
                        XvaOperand::Const(c) => c.to_readable(
                            context.local_address_kind,
                            context.global_address_kind,
                            mode.supports_rel_addr(),
                            Some(r.size(mode) as usize),
                        ),
                        XvaOperand::FrameAddr(_) => todo!(),
                    };

                    let mut ops = Vec::new();

                    ops.push(XvaStatement::RawInstr(Instruction::new(
                        X86Opcode::Cmp,
                        vec![Operand::Register(Register::new(r)), opr],
                    )));

                    ops.push(XvaStatement::RawInstr(Instruction::new(
                        X86Opcode::Jcc(Self::cmp_to_cc(*cmp)),
                        vec![Operand::RelSymbol(
                            RelocSym {
                                sym: *sym,
                                kind: context.local_address_kind,
                            },
                            None,
                        )],
                    )));

                    *stmt = XvaStatement::Elaborated(ops);

                    return;
                }
                crate::xva::BranchCmp::Test(xva_register) => todo!(),
            },
            XvaStatement::Jump(symbol) => Instruction::new(
                Opcode::new(X86Opcode::Jump),
                vec![Operand::RelSymbol(
                    RelocSym {
                        sym: *symbol,
                        kind: context.local_address_kind,
                    },
                    None,
                )],
            ),
            XvaStatement::Tailcall { dest, .. } => {
                let mut oprs = Vec::with_capacity(1);
                match *dest {
                    crate::xva::XvaOperand::Register(reg) => {
                        let XvaRegister::Physical(reg) = reg else {
                            panic!("Virtual Register during mce")
                        };
                        oprs.push(Operand::Register(reg))
                    }
                    crate::xva::XvaOperand::Const(xva_const) => {
                        oprs.push(xva_const.to_direct_rel(
                            context.local_address_kind,
                            context.global_call_address_kind,
                        ));
                    }
                    crate::xva::XvaOperand::FrameAddr(_) => unreachable!("Cannot call the stack"),
                }
                Instruction::new(Opcode::new(X86Opcode::Jump), oprs)
            }
            XvaStatement::Call { dest, .. } => {
                let mut oprs = Vec::with_capacity(1);
                match *dest {
                    crate::xva::XvaOperand::Register(reg) => {
                        let XvaRegister::Physical(reg) = reg else {
                            panic!("Virtual Register during mce")
                        };
                        oprs.push(Operand::Register(reg))
                    }
                    crate::xva::XvaOperand::Const(xva_const) => {
                        oprs.push(xva_const.to_direct_rel(
                            context.local_address_kind,
                            context.global_call_address_kind,
                        ));
                    }
                    crate::xva::XvaOperand::FrameAddr(_) => unreachable!("Cannot call the stack"),
                }

                Instruction::new(Opcode::new(X86Opcode::Call), oprs)
            }
            XvaStatement::Return => Instruction::new_nullary(X86Opcode::Ret),
            XvaStatement::Trap(_) => Instruction::new_nullary(X86Opcode::Ud2),
            XvaStatement::Noop(_) => todo!("special noop"),
            XvaStatement::Breakpoint => Instruction::new_nullary(X86Opcode::Int3),
            _ => unreachable!(),
        };

        *stmt = XvaStatement::RawInstr(instr);
    }

    fn lower_epilogue(
        &self,
        frame: &crate::xva::XvaFrameProperties,
        mode: X86Mode,
    ) -> Vec<XvaStatement> {
        let mode_gpr = mode.largest_gpr();
        let sp = GprName::sp.as_reg(mode_gpr);
        let mut epilogue = Vec::new();
        if frame.use_frame_pointer {
            let bp = GprName::bp.as_reg(mode_gpr);
            epilogue.push(XvaStatement::RawInstr(Instruction::new(
                Opcode::new(X86Opcode::Mov),
                vec![
                    Operand::Register(Register::new(sp)),
                    Operand::Register(Register::new(bp)),
                ],
            )));
            epilogue.push(XvaStatement::RawInstr(Instruction::new(
                Opcode::new(X86Opcode::Pop),
                vec![Operand::Register(Register::new(bp))],
            )));
        } else if frame.has_prologue {
            let size = frame.frame_size;
            epilogue.push(XvaStatement::RawInstr(Instruction::new(
                Opcode::new(X86Opcode::Add),
                vec![
                    Operand::Register(Register::new(sp)),
                    Operand::Immediate(size as u128),
                ],
            )));
        }
        epilogue
    }

    fn emit_prologue(
        &self,
        frame: &mut crate::xva::XvaFrameProperties,
        mode: X86Mode,
    ) -> Vec<Instruction> {
        let mode_gpr = mode.largest_gpr();
        let sp = GprName::sp.as_reg(mode_gpr);

        let mut used_size = 0;
        let mut align_frame = false;
        if frame.call_align < frame.frame_align {
            frame.use_frame_pointer = true;
            align_frame = true;
        }
        let mut instrs = Vec::new();
        if frame.use_frame_pointer {
            let bp = GprName::bp.as_reg(mode_gpr);
            let fptr_size = mode_gpr.size() as usize;
            frame.frame_size += fptr_size;
            used_size += 8;
            instrs.push(Instruction::new(
                Opcode::new(X86Opcode::Push),
                vec![Operand::Register(Register::new(bp))],
            ));
            instrs.push(Instruction::new(
                Opcode::new(X86Opcode::Mov),
                vec![
                    Operand::Register(Register::new(bp)),
                    Operand::Register(Register::new(sp)),
                ],
            ));
        }

        let mut align_offset = frame.call_align_offset;

        if align_frame {
            let align = !(frame.frame_align - 1) as u32;
            instrs.push(Instruction::new(
                Opcode::new(X86Opcode::And),
                vec![
                    Operand::Register(Register::new(sp)),
                    Operand::Immediate(align as u128),
                ],
            ));

            align_offset = 0;
        }
        let total_size = frame.frame_size + align_offset;

        let disp = total_size & (frame.frame_align - 1);

        if disp != 0 {
            frame.frame_size += frame.frame_align - disp;
        }

        let sub_size = frame.frame_size - used_size;

        if sub_size > 0 {
            instrs.push(Instruction::new(
                Opcode::new(X86Opcode::Sub),
                vec![
                    Operand::Register(Register::new(sp)),
                    Operand::Immediate(sub_size as u128),
                ],
            ));
        }

        frame.has_prologue = !instrs.is_empty();

        instrs
    }
}
