//! CBOR 编码约定与声明宏。

use minicbor::{Decode, Decoder, Encode, Encoder, decode, encode};

/// 恰好持有一个格式良好的 CBOR 数据项的原始字节。
#[derive(Clone, PartialEq, Eq)]
pub struct RawCbor(Vec<u8>);

impl RawCbor {
    /// 从字节构造，并要求其中恰好只有一个完整的 CBOR 数据项。
    pub fn from_bytes(bytes: impl Into<Vec<u8>>) -> Result<Self, decode::Error> {
        let bytes = bytes.into();
        let mut d = Decoder::new(&bytes);
        d.skip()?;
        if bytes.is_empty() || d.position() != bytes.len() {
            return Err(decode::Error::message(
                "RawCbor must contain exactly one CBOR item",
            ));
        }
        Ok(Self(bytes))
    }

    /// 返回原始 CBOR 字节。
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    /// 消费并返回原始 CBOR 字节。
    pub fn into_bytes(self) -> Vec<u8> {
        self.0
    }
}

impl core::fmt::Debug for RawCbor {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "RawCbor({} bytes)", self.0.len())
    }
}

impl<C> Encode<C> for RawCbor {
    fn encode<W: encode::Write>(
        &self,
        e: &mut Encoder<W>,
        _ctx: &mut C,
    ) -> Result<(), encode::Error<W::Error>> {
        encode::Write::write_all(e.writer_mut(), &self.0).map_err(encode::Error::write)
    }
}

impl<'b, C> Decode<'b, C> for RawCbor {
    fn decode(d: &mut Decoder<'b>, _ctx: &mut C) -> Result<Self, decode::Error> {
        let start = d.position();
        d.skip()?;
        let end = d.position();
        Ok(Self(d.input()[start..end].to_vec()))
    }
}

/// 生成以文本编码、带 `Unknown` 单元变体的线协议枚举。
macro_rules! wire_enum {
    (
        $(#[$meta:meta])*
        pub enum $name:ident {
            $(
                $(#[$variant_meta:meta])*
                $variant:ident = $text:literal
            ),* $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum $name {
            $(
                $(#[$variant_meta])*
                $variant,
            )*
            /// 解码时遇到的未知文本值。
            Unknown,
        }

        impl $name {
            /// 返回该变体在线协议中的文本值。
            pub fn as_str(&self) -> &'static str {
                match self {
                    $(Self::$variant => $text,)*
                    Self::Unknown => "unknown",
                }
            }
        }

        impl<C> minicbor::Encode<C> for $name {
            fn encode<W: minicbor::encode::Write>(
                &self,
                e: &mut minicbor::Encoder<W>,
                _ctx: &mut C,
            ) -> Result<(), minicbor::encode::Error<W::Error>> {
                match self {
                    Self::Unknown => Err(minicbor::encode::Error::message(concat!(
                        "cannot encode unknown ",
                        stringify!($name)
                    ))),
                    _ => {
                        e.str(self.as_str())?;
                        Ok(())
                    }
                }
            }
        }

        impl<'b, C> minicbor::Decode<'b, C> for $name {
            fn decode(
                d: &mut minicbor::Decoder<'b>,
                _ctx: &mut C,
            ) -> Result<Self, minicbor::decode::Error> {
                let value = d.str()?;
                Ok(match value {
                    $($text => Self::$variant,)*
                    _ => Self::Unknown,
                })
            }
        }
    };
}

/// 生成 map 结构的线协议编码；未知 key 跳过，重复或缺必填 key 报错。
macro_rules! wire_struct {
    (
        $(#[$meta:meta])*
        pub struct $name:ident {
            req {
                $(
                    $(#[$req_meta:meta])*
                    $req_field:ident : $req_ty:ty = $req_key:literal
                ),* $(,)?
            }
            opt {
                $(
                    $(#[$opt_meta:meta])*
                    $opt_field:ident : $opt_ty:ty = $opt_key:literal
                ),* $(,)?
            }
        }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Debug, PartialEq, Eq)]
        pub struct $name {
            $(
                $(#[$req_meta])*
                pub $req_field: $req_ty,
            )*
            $(
                $(#[$opt_meta])*
                pub $opt_field: $opt_ty,
            )*
        }

        impl $name {
            #[allow(unused_mut)]
            pub(crate) fn wire_field_count(&self) -> u64 {
                let mut count = 0u64;
                $(count += { let _ = stringify!($req_field); 1 };)*
                $(if self.$opt_field.is_some() {
                    count += 1;
                })*
                count
            }

            pub(crate) fn encode_wire_fields<W: minicbor::encode::Write, C>(
                &self,
                e: &mut minicbor::Encoder<W>,
                ctx: &mut C,
            ) -> Result<(), minicbor::encode::Error<W::Error>> {
                let _ = &e;
                let _ = &ctx;
                $(
                    e.str($req_key)?;
                    <$req_ty as minicbor::Encode<C>>::encode(&self.$req_field, e, ctx)?;
                )*
                $(
                    if let Some(value) = &self.$opt_field {
                        e.str($opt_key)?;
                        minicbor::Encode::<C>::encode(value, e, ctx)?;
                    }
                )*
                Ok(())
            }
        }

        impl<C> minicbor::Encode<C> for $name {
            fn encode<W: minicbor::encode::Write>(
                &self,
                e: &mut minicbor::Encoder<W>,
                ctx: &mut C,
            ) -> Result<(), minicbor::encode::Error<W::Error>> {
                e.map(self.wire_field_count())?;
                self.encode_wire_fields(e, ctx)
            }
        }

        impl<'b, C> minicbor::Decode<'b, C> for $name {
            fn decode(
                d: &mut minicbor::Decoder<'b>,
                ctx: &mut C,
            ) -> Result<Self, minicbor::decode::Error> {
                let _ = &ctx;
                let len = d
                    .map()?
                    .ok_or_else(|| minicbor::decode::Error::message("indefinite maps are not supported"))?;
                $(let mut $req_field: Option<$req_ty> = None;)*
                $(let mut $opt_field: Option<$opt_ty> = None;)*
                for _ in 0..len {
                    let key = d.str()?;
                    match key {
                        $(
                            $req_key => {
                                if $req_field.is_some() {
                                    return Err(minicbor::decode::Error::message(format!(
                                        "duplicate key {}",
                                        $req_key
                                    )));
                                }
                                $req_field = Some(<$req_ty as minicbor::Decode<'b, C>>::decode(d, ctx)?);
                            }
                        )*
                        $(
                            $opt_key => {
                                if $opt_field.is_some() {
                                    return Err(minicbor::decode::Error::message(format!(
                                        "duplicate key {}",
                                        $opt_key
                                    )));
                                }
                                $opt_field = Some(<$opt_ty as minicbor::Decode<'b, C>>::decode(d, ctx)?);
                            }
                        )*
                        _ => d.skip()?,
                    }
                }
                Ok(Self {
                    $(
                        $req_field: $req_field.ok_or_else(|| {
                            minicbor::decode::Error::message(format!(
                                "missing required key {}",
                                $req_key
                            ))
                        })?,
                    )*
                    $(
                        $opt_field: $opt_field.unwrap_or_default(),
                    )*
                })
            }
        }
    };
}

/// 生成固定长度 byte string 的标识符 newtype。
macro_rules! wire_bytes_newtype {
    (
        $(#[$meta:meta])*
        pub struct $name:ident([u8; $len:literal]);
    ) => {
        $(#[$meta])*
        #[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name([u8; $len]);

        impl $name {
            /// 返回底层字节。
            pub fn as_bytes(&self) -> &[u8; $len] {
                &self.0
            }

            /// 返回底层字节副本。
            pub fn into_bytes(self) -> [u8; $len] {
                self.0
            }
        }

        impl From<[u8; $len]> for $name {
            fn from(value: [u8; $len]) -> Self {
                Self(value)
            }
        }

        impl core::fmt::Debug for $name {
            fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                write!(f, concat!(stringify!($name), "("))?;
                for byte in self.0 {
                    write!(f, "{byte:02x}")?;
                }
                write!(f, ")")
            }
        }

        impl<C> minicbor::Encode<C> for $name {
            fn encode<W: minicbor::encode::Write>(
                &self,
                e: &mut minicbor::Encoder<W>,
                _ctx: &mut C,
            ) -> Result<(), minicbor::encode::Error<W::Error>> {
                e.bytes(&self.0)?;
                Ok(())
            }
        }

        impl<'b, C> minicbor::Decode<'b, C> for $name {
            fn decode(
                d: &mut minicbor::Decoder<'b>,
                _ctx: &mut C,
            ) -> Result<Self, minicbor::decode::Error> {
                let bytes = d.bytes()?;
                let bytes: [u8; $len] = bytes.try_into().map_err(|_| {
                    minicbor::decode::Error::message(concat!(
                        stringify!($name),
                        " has invalid byte length"
                    ))
                })?;
                Ok(Self(bytes))
            }
        }
    };
}

/// 把一个完整 CBOR 数据项解码成指定类型，并要求没有尾部字节。
pub(crate) fn decode_single<'b, T: Decode<'b, ()>>(bytes: &'b [u8]) -> Result<T, decode::Error> {
    let mut d = Decoder::new(bytes);
    let value = T::decode(&mut d, &mut ())?;
    if d.position() != bytes.len() {
        return Err(decode::Error::message("trailing bytes after CBOR item"));
    }
    Ok(value)
}
