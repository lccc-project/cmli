use bytemuck::{Pod, Zeroable};
use core::hash::Hash;
use std::ops::{BitAnd, BitOr, BitXor, Not, Shl};

pub const trait ByteOrder: Copy + Sized + Eq + Pod + Hash + core::fmt::Debug {
    const ZERO: Self = bytemuck::zeroed();
    const MASK: Self;
    #[doc(hidden)]
    fn swap_bytes(self) -> Self;

    #[doc(hidden)]
    fn from_le(self) -> Self {
        cfg_select! {
            target_endian = "little" => self,
            target_endian = "big" => self.swap_bytes(),
        }
    }

    #[doc(hidden)]
    fn to_le(self) -> Self {
        cfg_select! {
            target_endian = "little" => self,
            target_endian = "big" => self.swap_bytes(),
        }
    }

    #[doc(hidden)]
    fn from_be(self) -> Self {
        cfg_select! {
            target_endian = "little" => self.swap_bytes(),
            target_endian = "big" => self,
        }
    }

    #[doc(hidden)]
    fn to_be(self) -> Self {
        cfg_select! {
            target_endian = "little" => self.swap_bytes(),
            target_endian = "big" => self,
        }
    }
}

pub const trait OrderedInt: Copy + Sized + Eq + Pod + Hash + core::fmt::Debug {
    type Underlying: const ByteOrder;

    type Rebind<I: const ByteOrder>: const OrderedInt<Underlying = I>;

    fn new(val: Self::Underlying) -> Self;

    fn get(self) -> Self::Underlying;

    /// Gets the value of the underlying bits without swapping endian.
    ///
    /// This can only be correctly used to compute a bitwise operation on the result
    fn fast_get(self) -> Self::Underlying {
        bytemuck::must_cast(self)
    }

    /// Turns underlying bits into the [`OrderedInt`] without swapping endian.
    ///
    /// This can only be correctly used to compute a bitwise operation on the result
    fn fast_new(val: Self::Underlying) -> Self {
        bytemuck::must_cast(val)
    }
}

macro_rules! impl_from_int {
    ($($v:ident),*) => {
        $(
            const impl ByteOrder for $v {
                const MASK: Self = !0;
                fn swap_bytes(self) -> Self {
                    Self::swap_bytes(self)
                }
            }
        )*
    }
}

impl_from_int!(u8, i8, u16, i16, u32, i32, u64, i64, u128, i128);

macro_rules! ByteOrder {
    derive() ($(#[$meta:meta])* $vis:vis struct $name:ident ($(#[$fmeta:meta])* $fvis:vis $fty:ty);) => {
        const impl $crate::file::misc::ByteOrder for $name {
            const MASK: Self = Self(<$fty as $crate::file::misc::ByteOrder>::MASK);
            fn swap_bytes(self) -> Self {
                Self($crate::file::misc::ByteOrder::swap_bytes(self.0))
            }
        }
    };
}

#[derive(Copy, Clone, PartialEq, Eq, Hash)]
pub struct LeInt<I>(I);

unsafe impl<I: Zeroable> Zeroable for LeInt<I> {}
unsafe impl<I: ByteOrder> Pod for LeInt<I> {}

impl<I: ByteOrder> Default for LeInt<I> {
    fn default() -> Self {
        const { bytemuck::zeroed() }
    }
}

impl<I: const ByteOrder> LeInt<I> {
    pub const fn new(val: I) -> Self {
        Self(val.to_le())
    }

    pub const fn get(self) -> I {
        self.0.from_le()
    }
}

impl<I: const ByteOrder + core::fmt::Debug> core::fmt::Debug for LeInt<I> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.get().fmt(f)
    }
}

impl<I: const ByteOrder + core::fmt::Display> core::fmt::Display for LeInt<I> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        core::fmt::Display::fmt(&self.0, f)
    }
}

impl<I: const ByteOrder + core::fmt::Octal> core::fmt::Octal for LeInt<I> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        core::fmt::Octal::fmt(&self.0, f)
    }
}

impl<I: const ByteOrder + core::fmt::Binary> core::fmt::Binary for LeInt<I> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        core::fmt::Binary::fmt(&self.0, f)
    }
}

impl<I: const ByteOrder + core::fmt::LowerHex> core::fmt::LowerHex for LeInt<I> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        core::fmt::LowerHex::fmt(&self.0, f)
    }
}

impl<I: const ByteOrder + core::fmt::UpperHex> core::fmt::UpperHex for LeInt<I> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        core::fmt::UpperHex::fmt(&self.0, f)
    }
}

const impl<I: const ByteOrder> OrderedInt for LeInt<I> {
    type Underlying = I;

    type Rebind<R: const ByteOrder> = LeInt<R>;

    fn new(val: Self::Underlying) -> Self {
        LeInt::new(val)
    }

    fn get(self) -> Self::Underlying {
        self.get()
    }
}

#[derive(Copy, Clone, PartialEq, Eq, Hash)]
pub struct BeInt<I>(I);

unsafe impl<I: Zeroable> Zeroable for BeInt<I> {}
unsafe impl<I: ByteOrder> Pod for BeInt<I> {}

impl<I: ByteOrder> Default for BeInt<I> {
    fn default() -> Self {
        const { bytemuck::zeroed() }
    }
}

impl<I: const ByteOrder> BeInt<I> {
    pub const fn new(val: I) -> Self {
        Self(val.to_be())
    }

    pub const fn get(self) -> I {
        self.0.from_be()
    }
}

impl<I: const ByteOrder + core::fmt::Debug> core::fmt::Debug for BeInt<I> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.get().fmt(f)
    }
}

impl<I: const ByteOrder + core::fmt::Display> core::fmt::Display for BeInt<I> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        core::fmt::Display::fmt(&self.0, f)
    }
}

impl<I: const ByteOrder + core::fmt::Octal> core::fmt::Octal for BeInt<I> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        core::fmt::Octal::fmt(&self.0, f)
    }
}

impl<I: const ByteOrder + core::fmt::Binary> core::fmt::Binary for BeInt<I> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        core::fmt::Binary::fmt(&self.0, f)
    }
}

impl<I: const ByteOrder + core::fmt::LowerHex> core::fmt::LowerHex for BeInt<I> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        core::fmt::LowerHex::fmt(&self.0, f)
    }
}

impl<I: const ByteOrder + core::fmt::UpperHex> core::fmt::UpperHex for BeInt<I> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        core::fmt::UpperHex::fmt(&self.0, f)
    }
}

const impl<I: const ByteOrder> OrderedInt for BeInt<I> {
    type Underlying = I;

    type Rebind<R: const ByteOrder> = BeInt<R>;

    fn new(val: Self::Underlying) -> Self {
        Self::new(val)
    }

    fn get(self) -> Self::Underlying {
        self.get()
    }
}

macro_rules! concat_const {
    ($($e:expr),*) => {
        {
            const {
                let (arr, len): (&'static [u8; _], usize) = const {
                    let strs: [&str; _] = [$($e),*];

                    let mut t_len = 0usize;


                    let mut buf = [0u8; 256];

                    let mut i = 0;

                    while i < strs.len() {
                        let mut j = 0;

                        let b = strs[i].as_bytes();

                        while j < b.len() {
                            if t_len == 256 {
                                panic!("Total length of string exceeds 256")
                            }

                            buf[t_len] = b[j];

                            t_len += 1;
                            j += 1;

                        }
                        i += 1;
                    }


                    (&{buf}, t_len)
                };

                unsafe { core::str::from_raw_parts(arr as *const u8, len)}
            }

        }
    }
}
