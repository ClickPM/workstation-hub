// CBOR frame protocol: [u32 BE length][CBOR map], max 1 MiB, text keys.
use anyhow::{Result, anyhow};


#[derive(Debug, Clone, PartialEq)]
pub enum Val {
    S(String),
    U(u64),
    B(bool),
    Arr(Vec<Val>),
    Map(Vec<(String, Val)>),
}

impl Val {
    pub fn get<'a>(&'a self, key: &str) -> Option<&'a Val> {
        if let Val::Map(fields) = self {
            fields.iter().find(|(k, _)| k == key).map(|(_, v)| v)
        } else {
            None
        }
    }
    pub fn as_u64(&self) -> Option<u64> {
        if let Val::U(u) = self { Some(*u) } else { None }
    }
    pub fn as_str(&self) -> Option<&str> {
        if let Val::S(s) = self { Some(s) } else { None }
    }
    pub fn as_bool(&self) -> Option<bool> {
        if let Val::B(b) = self { Some(*b) } else { None }
    }
    pub fn s(v: &str) -> Val {
        Val::S(v.to_string())
    }
}

pub fn encode(v: &Val) -> Vec<u8> {
    let mut buf = Vec::with_capacity(256);
    {
        let mut e = minicbor::Encoder::new(&mut buf);
        enc_val(&mut e, v);
    }
    buf
}

fn enc_val(e: &mut minicbor::Encoder<&mut Vec<u8>>, v: &Val) {
    match v {
        Val::S(s) => {
            let _ = e.str(s);
        }
        Val::U(u) => {
            let _ = e.u64(*u);
        }
        Val::B(b) => {
            let _ = e.bool(*b);
        }
        Val::Arr(items) => {
            let _ = e.array(items.len() as u64);
            for it in items {
                enc_val(e, it);
            }
        }
        Val::Map(fields) => {
            let _ = e.map(fields.len() as u64);
            for (k, val) in fields {
                let _ = e.str(k);
                enc_val(e, val);
            }
        }
    }
}

pub fn decode(bytes: &[u8]) -> Result<Val> {
    let mut d = minicbor::Decoder::new(bytes);
    dec_val(&mut d)
}

fn dec_val(d: &mut minicbor::Decoder) -> Result<Val> {
    use minicbor::data::Type;
    match d.datatype()? {
        Type::String => Ok(Val::S(d.str()?.to_string())),
        Type::U8 | Type::U16 | Type::U32 | Type::U64 => Ok(Val::U(d.u64()?)),
        Type::Bool => Ok(Val::B(d.bool()?)),
        Type::Array => {
            let len = d
                .array()?
                .ok_or_else(|| anyhow!("indefinite array unsupported"))?;
            let mut items = Vec::with_capacity(len as usize);
            for _ in 0..len {
                items.push(dec_val(d)?);
            }
            Ok(Val::Arr(items))
        }
        Type::Map => {
            let len = d
                .map()?
                .ok_or_else(|| anyhow!("indefinite map unsupported"))?;
            let mut fields = Vec::with_capacity(len as usize);
            for _ in 0..len {
                let key = d.str()?.to_string();
                let val = dec_val(d)?;
                fields.push((key, val));
            }
            Ok(Val::Map(fields))
        }
        other => Err(anyhow!("unsupported cbor type: {other:?}")),
    }
}

/// Frame read over an overlapped server-side pipe. Ok(None) = EOF.
pub fn read_frame_ov(p: &crate::winpipe::OvPipe) -> Result<Option<Vec<u8>>> {
    let mut hdr = [0u8; 4];
    let mut got = 0usize;
    while got < 4 {
        match p.read(&mut hdr[got..])? {
            None => {
                if got == 0 {
                    return Ok(None);
                }
                return Err(anyhow::anyhow!("eof mid-frame-header"));
            }
            Some(0) => return Err(anyhow::anyhow!("zero-length read")),
            Some(n) => got += n,
        }
    }
    let len = u32::from_be_bytes(hdr) as usize;
    if len > 1024 * 1024 {
        return Err(anyhow::anyhow!("frame too large: {len}"));
    }
    let mut buf = vec![0u8; len];
    let mut got = 0usize;
    while got < len {
        match p.read(&mut buf[got..])? {
            None => return Err(anyhow::anyhow!("eof mid-frame")),
            Some(0) => return Err(anyhow::anyhow!("zero-length read")),
            Some(n) => got += n,
        }
    }
    Ok(Some(buf))
}

pub fn write_frame_ov(p: &crate::winpipe::OvPipe, payload: &[u8]) -> Result<()> {
    let len = (payload.len() as u32).to_be_bytes();
    p.write_all(&len)?;
    p.write_all(payload)?;
    Ok(())
}
