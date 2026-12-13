macro_rules! impl_sequential {
    ($($name:ident),* $(,)?) => {
        $(
            impl $crate::core::sequential::Sequential for $name {
                fn get(&self) -> Self {
                    *self
                }

                fn next(&mut self) -> Self {
                    let current = *self;
                    match current.seq.checked_add(1) {
                        Some(next_seq) => self.seq = next_seq,
                        None => {
                            self.seq = 0;
                            self.epoch += 1;
                        }
                    }
                    current
                }
            }
        )*
    };
}

macro_rules! impl_fixed_point {
    ($($name:ident($inner:ty)),* $(,)?) => {
        $(
            impl $name {
                pub const ZERO: Self = Self(0);
                pub const ONE: Self = Self(1);
                pub const MAX: Self = Self(<$inner>::MAX);
                pub const MAX_ORDER: Self = Self(<$inner>::MAX >> (<$inner>::BITS / 2));

                pub const fn new(raw: $inner) -> Self {
                    Self(raw)
                }

                pub const fn raw(self) -> $inner {
                    self.0
                }

                pub const fn is_zero(self) -> bool {
                    self.0 == 0
                }

                pub const fn is_positive(self) -> bool {
                    self.0 > 0
                }

                pub const fn is_valid_order(self) -> bool {
                    self.0 > 0 && self.0 <= Self::MAX_ORDER.0
                }

                pub const fn is_multiple_of(self, step: Self) -> bool {
                    step.0 > 0 && self.0.is_multiple_of(step.0)
                }

                pub fn checked_add(self, rhs: Self) -> ::core::option::Option<Self> {
                    self.0.checked_add(rhs.0).map(Self)
                }

                pub fn checked_sub(self, rhs: Self) -> ::core::option::Option<Self> {
                    self.0.checked_sub(rhs.0).map(Self)
                }

                pub fn saturating_add(self, rhs: Self) -> Self {
                    Self(self.0.saturating_add(rhs.0))
                }

                pub fn saturating_sub(self, rhs: Self) -> Self {
                    Self(self.0.saturating_sub(rhs.0))
                }
            }

            impl $crate::core::types::FixedPoint for $name {
                type Raw = $inner;

                const ZERO: Self = Self::ZERO;
                const ONE: Self = Self::ONE;
                const MAX: Self = Self::MAX;
                const MAX_ORDER: Self = Self::MAX_ORDER;

                fn is_zero(self) -> bool {
                    Self::is_zero(self)
                }

                fn is_positive(self) -> bool {
                    Self::is_positive(self)
                }

                fn is_valid_order(self) -> bool {
                    Self::is_valid_order(self)
                }

                fn is_multiple_of(self, step: Self) -> bool {
                    Self::is_multiple_of(self, step)
                }

                fn into_raw(self) -> Self::Raw {
                    self.0
                }

                fn checked_add(self, rhs: Self) -> ::core::option::Option<Self> {
                    Self::checked_add(self, rhs)
                }

                fn checked_sub(self, rhs: Self) -> ::core::option::Option<Self> {
                    Self::checked_sub(self, rhs)
                }

                fn saturating_add(self, rhs: Self) -> Self {
                    Self::saturating_add(self, rhs)
                }

                fn saturating_sub(self, rhs: Self) -> Self {
                    Self::saturating_sub(self, rhs)
                }
            }

            impl ::core::fmt::Display for $name {
                fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                    ::core::fmt::Display::fmt(&self.0, f)
                }
            }

            impl ::core::ops::Add for $name {
                type Output = Self;

                fn add(self, rhs: Self) -> Self::Output {
                    self.checked_add(rhs)
                        .expect(concat!(stringify!($name), " overflow"))
                }
            }

            impl ::core::ops::Sub for $name {
                type Output = Self;

                fn sub(self, rhs: Self) -> Self::Output {
                    self.checked_sub(rhs)
                        .expect(concat!(stringify!($name), " underflow"))
                }
            }

            impl ::core::ops::AddAssign for $name {
                fn add_assign(&mut self, rhs: Self) {
                    *self = *self + rhs;
                }
            }

            impl ::core::ops::SubAssign for $name {
                fn sub_assign(&mut self, rhs: Self) {
                    *self = *self - rhs;
                }
            }

            impl ::core::iter::Sum for $name {
                fn sum<I: ::core::iter::Iterator<Item = Self>>(iter: I) -> Self {
                    iter.fold(Self::ZERO, |acc, x| acc + x)
                }
            }
        )*
    };
}
