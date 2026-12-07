use std::{
    borrow::Cow,
    marker::PhantomData,
    mem::ManuallyDrop,
    num::NonZeroUsize,
    ops::{BitAnd, BitOr, BitXor, Not, Shl, Shr},
};

use crate::{
    file::{
        Format, SectionData,
        elf::{
            ident::{ELFMAG, ElfIdent, ElfVersion},
            private::Sealed,
        },
        misc::{BeInt, ByteOrder, LeInt, OrderedInt},
    },
    reloc::RelocationKind,
};
use bytemuck::{Pod, Zeroable};
use indexmap::{IndexMap, IndexSet};
use uuid::Uuid;

pub mod ident {
    use bytemuck::{Pod, Zeroable};
    pub const ELFMAG: [u8; 4] = *b"\x7FELF";

    fake_enum::fake_enum! {
        #[repr(u8)]
        #[derive(Pod, Zeroable, Hash)]
        pub enum struct ElfClass {
            ELFCLASSNONE = 0,
            ELFCLASS32 = 1,
            ELFCLASS64 = 2,
        }
    }

    fake_enum::fake_enum! {
        #[repr(u8)]
        #[derive(Pod, Zeroable, Hash)]
        pub enum struct ElfData {
            ELFDATANONE = 0,
            ELFDATA2LSB = 1,
            ELFDATA2MSB = 2,
        }
    }

    fake_enum::fake_enum! {
        #[repr(u8)]
        #[derive(Pod, Zeroable, Hash)]
        pub enum struct ElfVersion {
            ELFDATANONE = 0,
            EV_CURRENT = 1,
        }
    }

    #[repr(C)]
    #[derive(Copy, Clone, Debug, Hash, PartialEq, Eq, Pod, Zeroable)]
    pub struct ElfIdent {
        pub elf_mag: [u8; 4],
        pub elf_class: ElfClass,
        pub elf_data: ElfData,
        pub elf_version: ElfVersion,
        pub elf_osabi: u8,
        pub elf_abiver: u8,
        #[doc(hidden)]
        pub elf_pad: [u8; 7],
    }

    const _: () = assert!(core::mem::size_of::<ElfIdent>() == 16);
}

mod private {
    pub trait Sealed {}
}

impl private::Sealed for u32 {}
impl private::Sealed for u64 {}

pub trait ElfClass:
    const ByteOrder
    + core::fmt::LowerHex
    + core::fmt::UpperHex
    + Sealed
    + const Shr<u32, Output = Self>
    + const BitAnd<Output = Self>
{
    type DiffTy: const ByteOrder + core::fmt::LowerHex + core::fmt::UpperHex;
    type SymbolEnt<D: ElfData<Underlying = Self>, M, O>: Pod
    where
        M: 'static + Copy,
        O: 'static + Copy;
    const CLASS: ident::ElfClass;
    const BITS: u32;
}

impl ElfClass for u32 {
    type DiffTy = i32;
    type SymbolEnt<D: ElfData<Underlying = Self>, M: 'static + Copy, O: 'static + Copy> =
        symbol::ElfSyment32<D, M, O>;
    const CLASS: ident::ElfClass = ident::ElfClass::ELFCLASS32;
    const BITS: u32 = 32;
}
impl ElfClass for u64 {
    type DiffTy = i64;
    type SymbolEnt<D: ElfData<Underlying = Self>, M: 'static + Copy, O: 'static + Copy> =
        symbol::ElfSyment64<D, M, O>;
    const CLASS: ident::ElfClass = ident::ElfClass::ELFCLASS64;
    const BITS: u32 = 64;
}

pub trait ElfData:
    const OrderedInt<Underlying: ElfClass + core::fmt::UpperHex + core::fmt::LowerHex>
{
    const DATA: ident::ElfData;
    const BITS: u32;
}

impl<C: ElfClass> ElfData for LeInt<C> {
    const DATA: ident::ElfData = ident::ElfData::ELFDATA2LSB;
    const BITS: u32 = C::BITS;
}
impl<C: ElfClass> ElfData for BeInt<C> {
    const DATA: ident::ElfData = ident::ElfData::ELFDATA2MSB;
    const BITS: u32 = C::BITS;
}

pub type ElfByte = u8;
pub type ElfHalf<D> = <D as OrderedInt>::Rebind<u16>;
pub type ElfShalf<D> = <D as OrderedInt>::Rebind<i16>;
pub type ElfWord<D> = <D as OrderedInt>::Rebind<u32>;
pub type ElfSword<D> = <D as OrderedInt>::Rebind<i32>;
pub type ElfXword<D> = <D as OrderedInt>::Rebind<u64>;
pub type ElfSxword<D> = <D as OrderedInt>::Rebind<i64>;
pub type ElfDisp<D> =
    <D as OrderedInt>::Rebind<<<D as OrderedInt>::Underlying as ElfClass>::DiffTy>;
pub type ElfAddr<D> = <D as OrderedInt>::Rebind<<D as OrderedInt>::Underlying>;
pub type ElfOff<D> = <D as OrderedInt>::Rebind<<D as OrderedInt>::Underlying>;
pub type ElfSize<D> = <D as OrderedInt>::Rebind<<D as OrderedInt>::Underlying>;

pub mod header {
    use bytemuck::{Pod, Zeroable};

    fake_enum::fake_enum! {
        #[repr(u16)]
        #[derive(Hash, Pod, Zeroable, ByteOrder)]
        pub enum struct ElfMachine {

        }
    }

    fake_enum::fake_enum! {
        #[repr(u16)]
        #[derive(Hash, Pod, Zeroable, ByteOrder)]
        pub enum struct ElfType {
            ET_NONE = 0,
            ET_REL = 1,
            ET_EXEC = 2,
            ET_DYN = 3,
            ET_CORE = 4,
        }
    }

    impl ElfType {
        pub const fn get_osabi<O: super::OsAbi>(self) -> Option<O::ElfType> {
            const {
                assert!(core::mem::size_of::<O::ElfType>() == core::mem::size_of::<Self>());
            }

            if 0xFE00 <= self.0 && self.0 < 0xFF00 {
                Some(bytemuck::must_cast(self))
            } else {
                None
            }
        }

        pub const fn get_psabi<M: super::Machine>(self) -> Option<M::ElfType> {
            const {
                assert!(core::mem::size_of::<M::ElfType>() == core::mem::size_of::<Self>());
            }

            if 0xFF00 <= self.0 {
                Some(bytemuck::must_cast(self))
            } else {
                None
            }
        }
    }
}

pub trait RelocType: const ByteOrder {
    fn from_kind(reloc: RelocationKind) -> Option<Self>
    where
        Self: Sized;
}

pub trait Machine: Copy + 'static {
    const EMACH: header::ElfMachine;

    const NAME: &str;

    const USE_RELA: bool = true;

    type ElfRelocationType: const ByteOrder + RelocType;
    type ElfType: const ByteOrder = header::ElfType;
    type ElfFlags: const ByteOrder = u32;
    type ElfSectionType: const ByteOrder = section::SectionType;
    type ElfSymbolType: const ByteOrder = symbol::ElfSymbolType;
    type ElfSymbolBind: const ByteOrder = symbol::ElfSymbolBind;
}

pub trait OsAbi: Copy + 'static {
    const EXT_OSABI: Option<Uuid> = None;
    const ABIVER: u8 = 0;

    const NAME: Option<&str>;

    type ElfType: const ByteOrder = header::ElfType;
    type ElfSectionType: const ByteOrder = section::SectionType;
    type ElfSymbolType: const ByteOrder = symbol::ElfSymbolType;
    type ElfSymbolBind: const ByteOrder = symbol::ElfSymbolBind;

    const STATIC_LIB_FILE_TYPE: Option<Self::ElfType> = None;
}

pub trait OsAbiConst<M>: OsAbi {
    const OSABI: u8;
}

#[derive(Copy, Clone, Debug, Hash, PartialEq, Eq)]
pub struct OsAbiGeneric;

impl OsAbi for OsAbiGeneric {
    const NAME: Option<&str> = None;
}

impl<M: Machine> OsAbiConst<M> for OsAbiGeneric {
    const OSABI: u8 = 0;
}

#[derive(Copy, Clone, Debug, Hash, PartialEq, Eq)]
pub struct Erased;

#[repr(C)]
#[derive(Copy, Clone, Hash, PartialEq, Eq)]
pub struct ElfType<D: ElfData, M = Erased, O = Erased>(
    <D as OrderedInt>::Rebind<header::ElfType>,
    PhantomData<(M, O)>,
);

unsafe impl<D: ElfData, M, O> bytemuck::Zeroable for ElfType<D, M, O> {}
unsafe impl<D: ElfData, M: Copy + 'static, O: Copy + 'static> Pod for ElfType<D, M, O> {}

impl<D: ElfData> core::fmt::Debug for ElfType<D> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl<D: ElfData, M: Machine> core::fmt::Debug for ElfType<D, M> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let val = self.0.get();

        if let Some(ty) = val.get_psabi::<M>() {
            ty.fmt(f)
        } else {
            val.fmt(f)
        }
    }
}

impl<D: ElfData, O: OsAbi> core::fmt::Debug for ElfType<D, Erased, O> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let val = self.0.get();

        if let Some(ty) = val.get_osabi::<O>() {
            ty.fmt(f)
        } else {
            val.fmt(f)
        }
    }
}

impl<D: ElfData, M: Machine, O: OsAbi> core::fmt::Debug for ElfType<D, M, O> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let val = self.0.get();

        if let Some(ty) = val.get_osabi::<O>() {
            ty.fmt(f)
        } else if let Some(ty) = val.get_psabi::<M>() {
            ty.fmt(f)
        } else {
            val.fmt(f)
        }
    }
}

pub type ElfMachine<D> = <D as OrderedInt>::Rebind<header::ElfMachine>;

#[derive(Copy, Clone, Hash, PartialEq, Eq)]
#[repr(transparent)]
pub struct ElfFlags<D: ElfData, M = Erased>(<D as OrderedInt>::Rebind<u32>, PhantomData<M>);

impl<D: ElfData, M> Not for ElfFlags<D, M> {
    type Output = Self;

    fn not(self) -> Self::Output {
        Self(
            <D as OrderedInt>::Rebind::<u32>::fast_new(!self.0.fast_get()),
            PhantomData,
        )
    }
}

impl<D: ElfData, M> BitOr for ElfFlags<D, M> {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        Self(
            <D as OrderedInt>::Rebind::<u32>::fast_new(self.0.fast_get() | rhs.0.fast_get()),
            PhantomData,
        )
    }
}

impl<D: ElfData, M> BitAnd for ElfFlags<D, M> {
    type Output = Self;

    fn bitand(self, rhs: Self) -> Self::Output {
        Self(
            <D as OrderedInt>::Rebind::<u32>::fast_new(self.0.fast_get() & rhs.0.fast_get()),
            PhantomData,
        )
    }
}

impl<D: ElfData, M> BitXor for ElfFlags<D, M> {
    type Output = Self;

    fn bitxor(self, rhs: Self) -> Self::Output {
        Self(
            <D as OrderedInt>::Rebind::<u32>::fast_new(self.0.fast_get() ^ rhs.0.fast_get()),
            PhantomData,
        )
    }
}

impl<D: ElfData, M> ElfFlags<D, M> {
    pub const fn empty() -> Self {
        bytemuck::zeroed()
    }
}

impl<D: ElfData, M: Machine> ElfFlags<D, M> {
    pub const fn from_mach(val: M::ElfFlags) -> Self {
        const {
            assert!(core::mem::size_of::<M::ElfFlags>() == core::mem::size_of::<Self>());
        }
        Self(OrderedInt::new(bytemuck::must_cast(val)), PhantomData)
    }

    pub const fn into_mach(self) -> M::ElfFlags {
        const {
            assert!(core::mem::size_of::<M::ElfFlags>() == core::mem::size_of::<Self>());
        }
        bytemuck::must_cast(self.0.get())
    }
}

unsafe impl<D: ElfData, M> Zeroable for ElfFlags<D, M> {}
unsafe impl<D: ElfData, M: Copy + 'static> Pod for ElfFlags<D, M> {}

impl<D: ElfData> core::fmt::Debug for ElfFlags<D> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl<D: ElfData, M: Machine> core::fmt::Debug for ElfFlags<D, M> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        const {
            assert!(core::mem::size_of::<M::ElfFlags>() == core::mem::size_of::<Self>());
        }
        let flags: M::ElfFlags = bytemuck::must_cast(self.0.get());

        flags.fmt(f)
    }
}

#[repr(C)]
#[derive(Copy, Clone, Hash, PartialEq, Eq)]
pub struct ElfHeader<D: ElfData, M = Erased, O = Erased> {
    pub e_ident: ElfIdent,
    pub e_type: ElfType<D, M, O>,
    pub e_mach: ElfMachine<D>,
    pub e_version: ElfHalf<D>,
    pub e_entry: ElfAddr<D>,
    pub e_phoff: ElfOff<D>,
    pub e_shoff: ElfOff<D>,
    pub e_flags: ElfFlags<D, M>,
    pub e_ehsize: ElfHalf<D>,
    pub e_phentsize: ElfHalf<D>,
    pub e_phnum: ElfHalf<D>,
    pub e_shentsize: ElfHalf<D>,
    pub e_shnum: ElfHalf<D>,
    pub e_shstrndx: ElfSectionNum<D>,
}

unsafe impl<D: ElfData, M, O> Zeroable for ElfHeader<D, M, O> {}
unsafe impl<D: ElfData, M: 'static + Copy, O: 'static + Copy> Pod for ElfHeader<D, M, O> {}

impl<D: ElfData, M, O> core::fmt::Debug for ElfHeader<D, M, O>
where
    ElfType<D, M, O>: core::fmt::Debug,
    ElfFlags<D, M>: core::fmt::Debug,
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ElfHeader")
            .field("e_ident", &self.e_ident)
            .field("e_type", &self.e_type)
            .field("e_mach", &self.e_mach)
            .field("e_version", &self.e_version)
            .field_with("e_addr", |f| {
                f.write_fmt(format_args!(
                    "{:#01$X}",
                    self.e_entry.get(),
                    2 + core::mem::size_of::<D>() * 2
                ))
            })
            .field_with("e_phoff", |f| {
                f.write_fmt(format_args!(
                    "{:#01$X}",
                    self.e_phoff.get(),
                    2 + core::mem::size_of::<D>() * 2
                ))
            })
            .field_with("e_shoff", |f| {
                f.write_fmt(format_args!(
                    "{:#01$X}",
                    self.e_shoff.get(),
                    2 + core::mem::size_of::<D>() * 2
                ))
            })
            .field("e_flags", &self.e_flags)
            .field("e_ehsize", &self.e_ehsize)
            .field("e_phentsize", &self.e_phentsize)
            .field("e_phnum", &self.e_phnum)
            .field("e_shentsize", &self.e_shentsize)
            .field("e_shnum", &self.e_shnum)
            .field("e_shstrndx", &self.e_shstrndx)
            .finish()
    }
}

pub mod section {
    use bytemuck::{Pod, Zeroable};

    use crate::file::elf::Machine;

    fake_enum::fake_enum! {
        #[repr(pub u32)]
        #[derive(Hash, Pod, Zeroable, ByteOrder)]
        pub enum struct SectionType {
            SHT_NULL = 0,
            SHT_PROGBITS = 1,
            SHT_SYMTAB = 2,
            SHT_STRTAB = 3,
            SHT_RELA = 4,
            SHT_HASH = 5,
            SHT_DYNAMIC = 6,
            SHT_NOTE = 7,
            SHT_NOBITS = 8,
            SHT_REL = 9,
            SHT_SHLIB = 10,
            SHT_DYNSYM = 11,
            SHT_INIT_ARRAY = 14,
            SHT_FINI_ARRAY = 15,
            SHT_PREINIT_ARRAY = 16,
            SHT_GROUP = 17,
            SHT_SYMTAB_SHNDX = 18,
            SHT_RELR = 19,
        }
    }

    impl SectionType {
        pub const fn get_osabi<O: super::OsAbi>(self) -> Option<O::ElfSectionType> {
            const {
                assert!(core::mem::size_of::<O::ElfSectionType>() == core::mem::size_of::<Self>());
            }
            match self.0 {
                0x60000000..0x70000000 => Some(bytemuck::must_cast(self)),
                _ => None,
            }
        }

        pub const fn get_psabi<M: super::Machine>(self) -> Option<M::ElfSectionType> {
            const {
                assert!(core::mem::size_of::<M::ElfSectionType>() == core::mem::size_of::<Self>());
            }
            match self.0 {
                0x70000000..0x80000000 => Some(bytemuck::must_cast(self)),
                _ => None,
            }
        }
    }

    #[repr(transparent)]
    #[derive(Copy, Clone, Hash, PartialEq, Eq, Pod, Zeroable, ByteOrder)]
    pub struct ElfSectionNum(pub u16);

    impl core::fmt::Debug for ElfSectionNum {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            match self.0 {
                0 => f.write_str("SHN_UNDEF"),
                v @ 1..0xFF00 => v.fmt(f),
                v @ 0xFF00..0xFF20 => f.write_fmt(format_args!("Proc Specific {v:#0X}")),
                v @ 0xFF20..0xFF40 => f.write_fmt(format_args!("OS Specific {v:#0X}")),
                0xFFF1 => f.write_str("SHN_ABS"),
                0xFFF2 => f.write_str("SHN_COMMON"),
                0xFFFF => f.write_str("SHN_XINDEX"),
                v => f.write_fmt(format_args!("{v:#06X}")),
            }
        }
    }
}

pub type ElfSectionNum<D> = <D as OrderedInt>::Rebind<section::ElfSectionNum>;

#[derive(Copy, Clone, Hash, PartialEq, Eq)]
#[repr(transparent)]
pub struct ElfSectionType<D: ElfData, M = Erased, O = Erased>(
    <D as OrderedInt>::Rebind<section::SectionType>,
    PhantomData<(M, O)>,
);

impl<D: ElfData> core::fmt::Debug for ElfSectionType<D> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.get().fmt(f)
    }
}

impl<D: ElfData, M: Machine> core::fmt::Debug for ElfSectionType<D, M> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let val = self.0.get();

        if let Some(ty) = val.get_psabi::<M>() {
            ty.fmt(f)
        } else {
            val.fmt(f)
        }
    }
}

impl<D: ElfData, O: OsAbi> core::fmt::Debug for ElfSectionType<D, Erased, O> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let val = self.0.get();

        if let Some(ty) = val.get_osabi::<O>() {
            ty.fmt(f)
        } else {
            val.fmt(f)
        }
    }
}

impl<D: ElfData, M: Machine, O: OsAbi> core::fmt::Debug for ElfSectionType<D, M, O> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let val = self.0.get();

        if let Some(ty) = val.get_osabi::<O>() {
            ty.fmt(f)
        } else if let Some(ty) = val.get_psabi::<M>() {
            ty.fmt(f)
        } else {
            val.fmt(f)
        }
    }
}

bitflags::bitflags! {
    #[derive(Copy, Clone, Debug, Hash, PartialEq)]
    pub struct SectionFlagsRaw : u32{
        const SHF_WRITE = 0x0000_0001;
        const SHF_ALLOC = 0x0000_0002;
        const SHF_EXECINSTR = 0x0000_0004;
        const SHF_MERGE = 0x0000_0010;
        const SHF_STRINGS = 0x0000_00020;
        const SHF_INFO_LINK = 0x0000_0040;
        const SHF_LINK_ORDER = 0x0000_0080;
        const SHF_OS_NONCONFORMING = 0x0000_0100;
        const SHF_GROUP = 0x0000_0200;
        const SHF_TLS = 0x0000_0400;
        const SHF_COMPRESSED = 0x0000_0800;
    }
}

unsafe impl Zeroable for SectionFlagsRaw {}
unsafe impl Pod for SectionFlagsRaw {}

#[derive(Copy, Clone, Hash, PartialEq, Eq)]
#[repr(C)]
pub struct ElfSectionHeader<D: ElfData, M = Erased, O = Erased> {
    pub sh_name: ElfWord<D>,
    pub sh_type: ElfSectionType<D, M, O>,
    pub sh_flags: ElfSize<D>,
    pub sh_addr: ElfAddr<D>,
    pub sh_offset: ElfOff<D>,
    pub sh_size: ElfSize<D>,
    pub sh_link: ElfWord<D>,
    pub sh_info: ElfWord<D>,
    pub sh_addralign: ElfSize<D>,
    pub sh_entsize: ElfSize<D>,
}

impl<D: ElfData, M, O> core::fmt::Debug for ElfSectionHeader<D, M, O>
where
    ElfSectionType<D, M, O>: core::fmt::Debug,
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ElfSectionHeader")
            .field("sh_name", &self.sh_name)
            .field("sh_type", &self.sh_type)
            .field_with("sh_flags", |f| {
                f.write_fmt(format_args!(
                    "{:#01$X}",
                    self.sh_flags.get(),
                    2 + core::mem::size_of::<D>() * 2
                ))
            })
            .field_with("sh_addr", |f| {
                f.write_fmt(format_args!(
                    "{:#01$X}",
                    self.sh_addr.get(),
                    2 + core::mem::size_of::<D>() * 2
                ))
            })
            .field_with("sh_offset", |f| {
                f.write_fmt(format_args!(
                    "{:#01$X}",
                    self.sh_offset.get(),
                    2 + core::mem::size_of::<D>() * 2
                ))
            })
            .field("sh_size", &self.sh_size)
            .field_with("sh_link", |f| {
                f.write_fmt(format_args!("{:#08X}", self.sh_link.get()))
            })
            .field_with("sh_info", |f| {
                f.write_fmt(format_args!("{:#08X}", self.sh_info.get()))
            })
            .field_with("sh_addralign", |f| {
                f.write_fmt(format_args!("{:#0X}", self.sh_addralign.get()))
            })
            .field("sh_entsize", &self.sh_entsize)
            .finish()
    }
}

#[derive(Copy, Clone, Hash, PartialEq, Eq)]
#[repr(transparent)]
pub struct ElfRelocInfo<D: ElfData, M = Erased>(D, PhantomData<M>);

impl<D: ElfData, M> ElfRelocInfo<D, M> {
    const fn type_bits() -> u32 {
        const {
            match D::BITS {
                32 => 8,
                64 => 32,
                _ => unreachable!(),
            }
        }
    }

    pub const fn symbol(&self) -> ElfWord<D> {
        let val = self.0.get() >> Self::type_bits();
        union Subtransmuter<I: Copy, O: Copy> {
            input: I,
            output: O,
        }

        unsafe { Subtransmuter { input: val }.output }
    }
}

impl<D: ElfData, M: Machine> ElfRelocInfo<D, M> {
    pub const fn reloc_type(&self) -> M::ElfFlags {
        let mask = const {
            assert!((core::mem::size_of::<M::ElfFlags>() as u32 * 8) <= Self::type_bits());

            <D::Underlying>::MASK >> (D::BITS - Self::type_bits())
        };

        let val = self.0.get() & mask;
        union Subtransmuter<I: Copy, O: Copy> {
            input: I,
            output: O,
        }

        unsafe { Subtransmuter { input: val }.output }
    }
}

impl<D: ElfData> core::fmt::Debug for ElfRelocInfo<D> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ElfRelocInfo")
            .field_with("r_type", |f| {
                f.write_fmt(format_args!(
                    "{ty:#0width$X}",
                    ty = self.0.get() & <D::Underlying>::MASK >> (D::BITS - Self::type_bits()),
                    width = (2 + Self::type_bits()) as usize
                ))
            })
            .field("r_sym", &self.symbol())
            .finish()
    }
}

impl<D: ElfData, M: Machine> core::fmt::Debug for ElfRelocInfo<D, M> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ElfRelocInfo")
            .field("r_type", &self.reloc_type())
            .field("r_sym", &self.symbol())
            .finish()
    }
}

#[derive(Copy, Clone, Debug, Hash, PartialEq, Eq)]
pub struct ElfRel<D: ElfData, M = Erased>
where
    ElfRelocInfo<D, M>: core::fmt::Debug,
{
    pub r_offset: ElfOff<D>,
    pub r_info: ElfRelocInfo<D, M>,
}

#[derive(Copy, Clone, Debug, Hash, PartialEq, Eq)]
#[repr(C)]
pub struct ElfRela<D: ElfData, M = Erased>
where
    ElfRelocInfo<D, M>: core::fmt::Debug,
{
    pub r_offset: ElfOff<D>,
    pub r_info: ElfRelocInfo<D, M>,
    pub r_addend: ElfOff<D>,
}

pub mod symbol {
    use super::*;

    #[derive(Copy, Clone, Hash, PartialEq, Eq)]
    #[repr(transparent)]
    pub struct ElfSymbolOther(pub u8);

    fake_enum::fake_enum! {
        #[repr(pub u8)]
        #[derive(Hash, Pod, Zeroable, ByteOrder)]
        pub enum struct ElfSymbolVisibility {
            STV_DEFAULT = 0,
            STV_INTERNAL = 1,
            STV_HIDDEN = 2,
            STV_PROTECTED = 3,
            STV_EXPORTED = 4,
            STV_SINGLETON = 5,
            STV_ELIMINATE = 6,
        }
    }

    impl ElfSymbolOther {
        pub const fn visibility(&self) -> ElfSymbolVisibility {
            ElfSymbolVisibility(self.0 & 0xF)
        }
    }

    impl core::fmt::Debug for ElfSymbolOther {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("ElfSymbolOther")
                .field("st_visibility", &self.visibility())
                .finish_non_exhaustive()
        }
    }

    #[derive(Copy, Clone, Hash, PartialEq, Eq)]
    #[repr(transparent)]
    pub struct ElfSymbolInfo<M = Erased, O = Erased>(u8, PhantomData<(M, O)>);

    impl<M, O> ElfSymbolInfo<M, O> {
        pub const fn new(bind: ElfSymbolBind, ty: ElfSymbolType) -> Self {
            Self((bind.0 << 4) | ty.0, PhantomData)
        }

        pub const fn symbol_type(&self) -> ElfSymbolType {
            ElfSymbolType(self.0 & 0xF)
        }

        pub const fn symbol_bind(&self) -> ElfSymbolBind {
            ElfSymbolBind(self.0 >> 4)
        }
    }

    impl core::fmt::Debug for ElfSymbolInfo {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("ElfSymbolInfo")
                .field("st_bind", &self.symbol_bind())
                .field("st_type", &self.symbol_type())
                .finish()
        }
    }

    impl<M: Machine> core::fmt::Debug for ElfSymbolInfo<M> {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            let ty = self.symbol_type();
            let bind = self.symbol_bind();
            let mut dbg = f.debug_struct("ElfSymbolInfo");

            if let Some(val) = bind.get_psabi::<M>() {
                dbg.field("st_bind", &val);
            } else {
                dbg.field("st_bind", &bind);
            }

            if let Some(val) = ty.get_psabi::<M>() {
                dbg.field("st_type", &val);
            } else {
                dbg.field("st_type", &ty);
            }

            dbg.finish()
        }
    }

    impl<O: OsAbi> core::fmt::Debug for ElfSymbolInfo<Erased, O> {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            let ty = self.symbol_type();
            let bind = self.symbol_bind();
            let mut dbg = f.debug_struct("ElfSymbolInfo");

            if let Some(val) = bind.get_osabi::<O>() {
                dbg.field("st_bind", &val);
            } else {
                dbg.field("st_bind", &bind);
            }

            if let Some(val) = ty.get_osabi::<O>() {
                dbg.field("st_type", &val);
            } else {
                dbg.field("st_type", &ty);
            }

            dbg.finish()
        }
    }

    impl<M: Machine, O: OsAbi> core::fmt::Debug for ElfSymbolInfo<M, O> {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            let ty = self.symbol_type();
            let bind = self.symbol_bind();
            let mut dbg = f.debug_struct("ElfSymbolInfo");

            if let Some(val) = bind.get_osabi::<O>() {
                dbg.field("st_bind", &val);
            } else if let Some(val) = bind.get_psabi::<M>() {
                dbg.field("st_bind", &val);
            } else {
                dbg.field("st_bind", &bind);
            }

            if let Some(val) = ty.get_osabi::<O>() {
                dbg.field("st_type", &val);
            } else if let Some(val) = ty.get_psabi::<M>() {
                dbg.field("st_type", &val);
            } else {
                dbg.field("st_type", &ty);
            }

            dbg.finish()
        }
    }

    #[derive(Copy, Clone, Hash, PartialEq, Eq)]
    #[repr(C)]
    pub struct ElfSyment32<D: ElfData<Underlying = u32>, M = Erased, O = Erased> {
        pub st_name: ElfWord<D>,
        pub st_value: ElfWord<D>,
        pub st_size: ElfWord<D>,
        pub st_info: ElfSymbolInfo<M, O>,
        pub st_other: ElfSymbolOther,
        pub st_shndx: ElfSectionNum<D>,
    }

    unsafe impl<D: ElfData<Underlying = u32>, M, O> Zeroable for ElfSyment32<D, M, O> {}
    unsafe impl<D: ElfData<Underlying = u32>, M: 'static + Copy, O: 'static + Copy> Pod
        for ElfSyment32<D, M, O>
    {
    }

    impl<D: ElfData<Underlying = u32>, M, O> core::fmt::Debug for ElfSyment32<D, M, O>
    where
        ElfSymbolInfo<M, O>: core::fmt::Debug,
    {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("ElfSym")
                .field("st_name", &self.st_name)
                .field("st_value", &self.st_value)
                .field("st_size", &self.st_size)
                .field("st_info", &self.st_info)
                .field("st_other", &self.st_other)
                .field("st_shndx", &self.st_shndx)
                .finish()
        }
    }

    #[derive(Copy, Clone, Hash, PartialEq, Eq)]
    #[repr(C)]
    pub struct ElfSyment64<D: ElfData<Underlying = u64>, M = Erased, O = Erased> {
        pub st_name: ElfWord<D>,
        pub st_info: ElfSymbolInfo<M, O>,
        pub st_other: ElfSymbolOther,
        pub st_shndx: ElfSectionNum<D>,
        pub st_value: ElfXword<D>,
        pub st_size: ElfXword<D>,
    }

    unsafe impl<D: ElfData<Underlying = u64>, M, O> Zeroable for ElfSyment64<D, M, O> {}
    unsafe impl<D: ElfData<Underlying = u64>, M: 'static + Copy, O: 'static + Copy> Pod
        for ElfSyment64<D, M, O>
    {
    }

    impl<D: ElfData<Underlying = u64>, M, O> core::fmt::Debug for ElfSyment64<D, M, O>
    where
        ElfSymbolInfo<M, O>: core::fmt::Debug,
    {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("ElfSym")
                .field("st_name", &self.st_name)
                .field("st_value", &self.st_value)
                .field("st_size", &self.st_size)
                .field("st_info", &self.st_info)
                .field("st_other", &self.st_other)
                .field("st_shndx", &self.st_shndx)
                .finish()
        }
    }

    fake_enum::fake_enum! {
        #[repr(pub u8)]
        #[derive(Hash, Pod, Zeroable, ByteOrder)]
        pub enum struct ElfSymbolType {
            STT_NOTYPE = 0,
            STT_OBJECT = 1,
            STT_FUNC = 2,
            STT_SECTION = 3,
            STT_FILE = 4,
            STT_COMMON = 5,
            STT_TLS = 6,
        }
    }

    impl ElfSymbolType {
        pub const fn get_psabi<M: Machine>(&self) -> Option<M::ElfSymbolType> {
            if 13 <= self.0 {
                Some(bytemuck::must_cast(self.0))
            } else {
                None
            }
        }

        pub const fn get_osabi<O: OsAbi>(&self) -> Option<O::ElfSymbolType> {
            if 10 <= self.0 && self.0 <= 12 {
                Some(bytemuck::must_cast(self.0))
            } else {
                None
            }
        }
    }

    fake_enum::fake_enum! {
        #[repr(pub u8)]
        #[derive(Hash, Pod, Zeroable, ByteOrder)]
        pub enum struct ElfSymbolBind {
            STT_NOTYPE = 0,
            STT_OBJECT = 1,
            STT_FUNC = 2,
            STT_SECTION = 3,
            STT_FILE = 4,
            STT_COMMON = 5,
            STT_TLS = 6,
        }
    }

    impl ElfSymbolBind {
        pub const fn get_psabi<M: Machine>(&self) -> Option<M::ElfSymbolBind> {
            if 13 <= self.0 {
                Some(bytemuck::must_cast(self.0))
            } else {
                None
            }
        }

        pub const fn get_osabi<O: OsAbi>(&self) -> Option<O::ElfSymbolBind> {
            if 10 <= self.0 && self.0 <= 12 {
                Some(bytemuck::must_cast(self.0))
            } else {
                None
            }
        }
    }
}

pub type ElfSyment<D, M = Erased, O = Erased> =
    <<D as OrderedInt>::Underlying as ElfClass>::SymbolEnt<D, M, O>;

pub struct ElfStringTable {
    pub strings: IndexMap<Cow<'static, [u8]>, u32>,
    pub total_size: u32,
}

pub struct ElfSymbol<D: ElfData, M: Copy + 'static = Erased, O: Copy + 'static = Erased> {
    pub syment: ElfSyment<D, M, O>,
    pub name: Cow<'static, str>,
}

pub enum ElfSectionBody<D: ElfData, M: Copy + 'static = Erased, O: Copy + 'static = Erased> {
    Generic(SectionData),
    Strings(ElfStringTable),
    Symtab(Vec<ElfSymbol<D, M, O>>),
}

pub struct ElfFileSection<D: ElfData, M: Copy + 'static = Erased, O: Copy + 'static = Erased> {
    header: ElfSectionHeader<D, M, O>,
    data: ElfSectionBody<D>,
}

pub struct ElfFile<D: ElfData, M: Copy + 'static = Erased, O: Copy + 'static = Erased> {
    format_ref: &'static ElfFormat<D, M, O>,
    header: ElfHeader<D, M, O>,
    section_headers: Option<Vec<ElfFileSection<D, M, O>>>,
    ext_abi: Option<Uuid>,
    symbol_table: Option<NonZeroUsize>,
}

impl<D: ElfData, M: Copy + 'static, O: Copy + 'static> ElfFile<D, M, O> {}

#[derive(Copy, Clone, Hash, PartialEq, Eq)]
pub struct ElfFormat<D: ElfData, M: Copy + 'static = Erased, O: Copy + 'static = Erased>(
    PhantomData<(D, M, O)>,
);

impl<C: ElfClass + Sync + 'static> Format for ElfFormat<LeInt<C>> {
    fn ident(&self) -> &'static str {
        concat_const!(
            "elf",
            match C::BITS {
                32 => "32",
                64 => "64",
                _ => unreachable!(),
            },
            "-little"
        )
    }
}

impl<C: ElfClass + Sync + 'static> Format for ElfFormat<BeInt<C>> {
    fn ident(&self) -> &'static str {
        concat_const!(
            "elf",
            match C::BITS {
                32 => "32",
                64 => "64",
                _ => unreachable!(),
            },
            "-big"
        )
    }
}

impl<D: ElfData + Sync + 'static, M: Machine + Sync, O: OsAbi + Sync> Format
    for ElfFormat<D, M, O>
{
    fn ident(&self) -> &'static str {
        concat_const!(
            "elf",
            match D::BITS {
                32 => "32",
                64 => "64",
                _ => unreachable!(),
            },
            "-",
            M::NAME,
            const {
                match O::NAME {
                    Some(_) => concat_const!(
                        "-",
                        const {
                            match O::NAME {
                                Some(val) => val,
                                None => unreachable!(),
                            }
                        }
                    ),
                    None => "",
                }
            }
        )
    }
}

#[derive(Copy, Clone, Hash, PartialEq, Eq)]
pub struct ElfFileBuilder<D: ElfData, M: Copy + 'static = Erased, O: Copy + 'static = Erased> {
    format_ref: &'static ElfFormat<D, M, O>,
    e_ident: ElfIdent,
    e_type: ElfType<D, M, O>,
    e_flags: ElfFlags<D, M>,
    e_machine: ElfMachine<D>,
    ext_abi: Option<Uuid>,
}

impl<D: ElfData, M: Copy + 'static, O: Copy + 'static> ElfFileBuilder<D, M, O> {
    const fn generic_new(
        format_ref: &'static ElfFormat<D, M, O>,
        elf_osabi: u8,
        e_machine: ElfMachine<D>,
        elf_abiver: u8,
        ext_abi: Option<Uuid>,
    ) -> Self {
        Self {
            format_ref,
            e_ident: ElfIdent {
                elf_mag: ELFMAG,
                elf_class: <D::Underlying as ElfClass>::CLASS,
                elf_data: D::DATA,
                elf_version: ElfVersion::EV_CURRENT,
                elf_osabi,
                elf_abiver,
                ..bytemuck::zeroed()
            },
            e_type: bytemuck::zeroed(),
            e_flags: bytemuck::zeroed(),
            e_machine,
            ext_abi,
        }
    }
}

impl<D: ElfData, M: Machine, O: OsAbiConst<M>> ElfFileBuilder<D, M, O> {
    pub const fn create_ident(format_ref: &'static ElfFormat<D, M, O>) -> Self {
        Self::generic_new(
            format_ref,
            O::OSABI,
            ElfMachine::<D>::new(M::EMACH),
            O::ABIVER,
            O::EXT_OSABI,
        )
    }
}

impl<D: ElfData, M: Machine, O: OsAbi> ElfFileBuilder<D, M, O> {
    pub const fn create_ext_ident(format_ref: &'static ElfFormat<D, M, O>) -> Self {
        let ext_abi = const {
            match O::EXT_OSABI {
                Some(abi) => abi,
                None => panic!("Requires EXT_OSABI"),
            }
        };
        Self::generic_new(
            format_ref,
            254,
            ElfMachine::<D>::new(M::EMACH),
            O::ABIVER,
            Some(ext_abi),
        )
    }
}

impl<D: ElfData, M: Machine, O: Copy + 'static> ElfFileBuilder<D, M, O> {
    #[must_use = "This returns a new value, and does not modify in-place"]
    pub fn with_flags(self, flags: ElfFlags<D, M>) -> Self {
        Self {
            e_flags: self.e_flags | flags,
            ..self
        }
    }
}

const fn size_of_as_u16<T>() -> u16 {
    const {
        let size = core::mem::size_of::<T>();

        assert!(size <= (u16::MAX as usize));

        size as u16
    }
}

impl<D: ElfData, M: Copy + 'static, O: Copy + 'static> ElfFileBuilder<D, M, O> {
    pub const fn build(self) -> ElfFile<D, M, O> {
        ElfFile {
            format_ref: self.format_ref,
            header: ElfHeader {
                e_ident: self.e_ident,
                e_type: self.e_type,
                e_mach: self.e_machine,
                e_version: ElfHalf::<D>::new(1),
                e_ehsize: ElfHalf::<D>::new(size_of_as_u16::<ElfHeader<D, M, O>>()),
                e_phentsize: ElfHalf::<D>::new(0),
                e_shentsize: ElfHalf::<D>::new(size_of_as_u16::<ElfSectionHeader<D, M, O>>()),
                e_flags: self.e_flags,
                ..bytemuck::zeroed()
            },
            section_headers: None,
            ext_abi: self.ext_abi,
            symbol_table: None,
        }
    }
}
