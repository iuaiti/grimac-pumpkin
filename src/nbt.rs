//! Zero-dependency, panic-free network unnamed binary NBT encoder/decoder matching
//! Calcite's `std.nbt.Tag` (`write_any` / `read_any`) and `calcite.kit` layouts.

/// Network unnamed binary NBT tag matching Calcite's `Tag` wire representation.
#[derive(Debug, Clone, PartialEq)]
pub enum Tag {
    End,
    Byte(i8),
    Short(i16),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    ByteArray(Vec<u8>),
    String(String),
    List(u8, Vec<Tag>),
    Compound(Vec<(String, Tag)>),
    IntArray(Vec<i32>),
    LongArray(Vec<i64>),
}

pub const TAG_END: u8 = 0;
pub const TAG_BYTE: u8 = 1;
pub const TAG_SHORT: u8 = 2;
pub const TAG_INT: u8 = 3;
pub const TAG_LONG: u8 = 4;
pub const TAG_FLOAT: u8 = 5;
pub const TAG_DOUBLE: u8 = 6;
pub const TAG_BYTE_ARRAY: u8 = 7;
pub const TAG_STRING: u8 = 8;
pub const TAG_LIST: u8 = 9;
pub const TAG_COMPOUND: u8 = 10;
pub const TAG_INT_ARRAY: u8 = 11;
pub const TAG_LONG_ARRAY: u8 = 12;

const MAX_DEPTH: usize = 64;

impl Tag {
    #[must_use]
    pub const fn id(&self) -> u8 {
        match self {
            Self::End => TAG_END,
            Self::Byte(_) => TAG_BYTE,
            Self::Short(_) => TAG_SHORT,
            Self::Int(_) => TAG_INT,
            Self::Long(_) => TAG_LONG,
            Self::Float(_) => TAG_FLOAT,
            Self::Double(_) => TAG_DOUBLE,
            Self::ByteArray(_) => TAG_BYTE_ARRAY,
            Self::String(_) => TAG_STRING,
            Self::List(_, _) => TAG_LIST,
            Self::Compound(_) => TAG_COMPOUND,
            Self::IntArray(_) => TAG_INT_ARRAY,
            Self::LongArray(_) => TAG_LONG_ARRAY,
        }
    }

    #[must_use]
    pub fn compound(entries: Vec<(&str, Tag)>) -> Self {
        Self::Compound(
            entries
                .into_iter()
                .map(|(k, v)| (k.to_owned(), v))
                .collect(),
        )
    }

    #[must_use]
    pub fn list(items: Vec<Tag>) -> Self {
        let elem_id = items.first().map_or(TAG_END, Self::id);
        Self::List(elem_id, items)
    }

    #[must_use]
    pub fn get(&self, key: &str) -> Option<&Tag> {
        let Self::Compound(entries) = self else {
            return None;
        };
        entries.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    #[must_use]
    pub fn get_str(&self, key: &str) -> Option<&str> {
        match self.get(key) {
            Some(Self::String(s)) => Some(s.as_str()),
            _ => None,
        }
    }

    #[must_use]
    pub fn get_i32(&self, key: &str) -> Option<i32> {
        match self.get(key) {
            Some(Self::Int(v)) => Some(*v),
            Some(Self::Short(v)) => Some(i32::from(*v)),
            Some(Self::Byte(v)) => Some(i32::from(*v)),
            Some(Self::Long(v)) => i32::try_from(*v).ok(),
            _ => None,
        }
    }

    #[must_use]
    pub fn get_i64(&self, key: &str) -> Option<i64> {
        match self.get(key) {
            Some(Self::Long(v)) => Some(*v),
            Some(Self::Int(v)) => Some(i64::from(*v)),
            Some(Self::Short(v)) => Some(i64::from(*v)),
            Some(Self::Byte(v)) => Some(i64::from(*v)),
            _ => None,
        }
    }

    /// Read a Calcite ABI handle stored as a `Tag::Long` (matching `Tag.Long(i64.wrap(handle.raw))`).
    #[must_use]
    pub fn get_u64_handle(&self, key: &str) -> Option<u64> {
        self.get_i64(key).map(|v| v as u64)
    }

    #[must_use]
    pub fn get_bool(&self, key: &str) -> Option<bool> {
        match self.get(key) {
            Some(Self::Byte(v)) => Some(*v != 0),
            Some(Self::Int(v)) => Some(*v != 0),
            _ => None,
        }
    }

    #[must_use]
    pub fn get_string_list(&self, key: &str) -> Vec<String> {
        let Some(Self::List(_, items)) = self.get(key) else {
            return Vec::new();
        };
        items
            .iter()
            .filter_map(|t| match t {
                Self::String(s) => Some(s.clone()),
                _ => None,
            })
            .collect()
    }
}

fn write_nbt_str(out: &mut Vec<u8>, s: &str) {
    let bytes = s.as_bytes();
    let len = bytes.len().min(usize::from(u16::MAX));
    out.extend_from_slice(&(len as u16).to_be_bytes());
    out.extend_from_slice(&bytes[..len]);
}

fn encode_payload(tag: &Tag, out: &mut Vec<u8>, depth: usize) {
    if depth > MAX_DEPTH {
        return;
    }
    match tag {
        Tag::End => {}
        Tag::Byte(v) => out.push(*v as u8),
        Tag::Short(v) => out.extend_from_slice(&v.to_be_bytes()),
        Tag::Int(v) => out.extend_from_slice(&v.to_be_bytes()),
        Tag::Long(v) => out.extend_from_slice(&v.to_be_bytes()),
        Tag::Float(v) => out.extend_from_slice(&v.to_be_bytes()),
        Tag::Double(v) => out.extend_from_slice(&v.to_be_bytes()),
        Tag::ByteArray(b) => {
            out.extend_from_slice(&(b.len() as i32).to_be_bytes());
            out.extend_from_slice(b);
        }
        Tag::String(s) => write_nbt_str(out, s),
        Tag::List(elem_id, items) => {
            let tid = if items.is_empty() { TAG_END } else { *elem_id };
            out.push(tid);
            out.extend_from_slice(&(items.len() as i32).to_be_bytes());
            for item in items {
                encode_payload(item, out, depth + 1);
            }
        }
        Tag::Compound(entries) => {
            for (k, v) in entries {
                if matches!(v, Tag::End) {
                    continue;
                }
                out.push(v.id());
                write_nbt_str(out, k);
                encode_payload(v, out, depth + 1);
            }
            out.push(TAG_END);
        }
        Tag::IntArray(arr) => {
            out.extend_from_slice(&(arr.len() as i32).to_be_bytes());
            for v in arr {
                out.extend_from_slice(&v.to_be_bytes());
            }
        }
        Tag::LongArray(arr) => {
            out.extend_from_slice(&(arr.len() as i32).to_be_bytes());
            for v in arr {
                out.extend_from_slice(&v.to_be_bytes());
            }
        }
    }
}

/// Encode `tag` in Calcite's unnamed network NBT format (`Tag.write_any`).
#[must_use]
pub fn encode_tag(tag: &Tag) -> Vec<u8> {
    let mut out = Vec::with_capacity(64);
    out.push(tag.id());
    encode_payload(tag, &mut out, 0);
    out
}

fn read_u8(buf: &[u8], pos: &mut usize) -> Option<u8> {
    let b = *buf.get(*pos)?;
    *pos += 1;
    Some(b)
}

fn read_exact<const N: usize>(buf: &[u8], pos: &mut usize) -> Option<[u8; N]> {
    let end = pos.checked_add(N)?;
    let slice = buf.get(*pos..end)?;
    let mut arr = [0_u8; N];
    arr.copy_from_slice(slice);
    *pos = end;
    Some(arr)
}

fn read_nbt_str(buf: &[u8], pos: &mut usize) -> Option<String> {
    let len = usize::from(u16::from_be_bytes(read_exact::<2>(buf, pos)?));
    let end = pos.checked_add(len)?;
    let bytes = buf.get(*pos..end)?;
    *pos = end;
    Some(String::from_utf8_lossy(bytes).into_owned())
}

fn decode_payload(kind: u8, buf: &[u8], pos: &mut usize, depth: usize) -> Option<Tag> {
    if depth > MAX_DEPTH {
        return None;
    }
    match kind {
        TAG_END => Some(Tag::End),
        TAG_BYTE => Some(Tag::Byte(read_u8(buf, pos)? as i8)),
        TAG_SHORT => Some(Tag::Short(i16::from_be_bytes(read_exact::<2>(buf, pos)?))),
        TAG_INT => Some(Tag::Int(i32::from_be_bytes(read_exact::<4>(buf, pos)?))),
        TAG_LONG => Some(Tag::Long(i64::from_be_bytes(read_exact::<8>(buf, pos)?))),
        TAG_FLOAT => Some(Tag::Float(f32::from_be_bytes(read_exact::<4>(buf, pos)?))),
        TAG_DOUBLE => Some(Tag::Double(f64::from_be_bytes(read_exact::<8>(buf, pos)?))),
        TAG_BYTE_ARRAY => {
            let len = i32::from_be_bytes(read_exact::<4>(buf, pos)?);
            let len = usize::try_from(len).ok()?;
            let end = pos.checked_add(len)?;
            let slice = buf.get(*pos..end)?;
            *pos = end;
            Some(Tag::ByteArray(slice.to_vec()))
        }
        TAG_STRING => Some(Tag::String(read_nbt_str(buf, pos)?)),
        TAG_LIST => {
            let elem_id = read_u8(buf, pos)?;
            let count = i32::from_be_bytes(read_exact::<4>(buf, pos)?);
            let count = usize::try_from(count).ok()?;
            if count > buf.len().saturating_sub(*pos) && elem_id != TAG_END {
                return None;
            }
            let mut items = Vec::with_capacity(count.min(256));
            for _ in 0..count {
                items.push(decode_payload(elem_id, buf, pos, depth + 1)?);
            }
            Some(Tag::List(elem_id, items))
        }
        TAG_COMPOUND => {
            let mut entries = Vec::new();
            loop {
                let child_id = read_u8(buf, pos)?;
                if child_id == TAG_END {
                    break;
                }
                let key = read_nbt_str(buf, pos)?;
                let val = decode_payload(child_id, buf, pos, depth + 1)?;
                entries.push((key, val));
            }
            Some(Tag::Compound(entries))
        }
        TAG_INT_ARRAY => {
            let count = i32::from_be_bytes(read_exact::<4>(buf, pos)?);
            let count = usize::try_from(count).ok()?;
            if count.checked_mul(4)? > buf.len().saturating_sub(*pos) {
                return None;
            }
            let mut out = Vec::with_capacity(count.min(256));
            for _ in 0..count {
                out.push(i32::from_be_bytes(read_exact::<4>(buf, pos)?));
            }
            Some(Tag::IntArray(out))
        }
        TAG_LONG_ARRAY => {
            let count = i32::from_be_bytes(read_exact::<4>(buf, pos)?);
            let count = usize::try_from(count).ok()?;
            if count.checked_mul(8)? > buf.len().saturating_sub(*pos) {
                return None;
            }
            let mut out = Vec::with_capacity(count.min(256));
            for _ in 0..count {
                out.push(i64::from_be_bytes(read_exact::<8>(buf, pos)?));
            }
            Some(Tag::LongArray(out))
        }
        _ => None,
    }
}

/// Decode unnamed network binary NBT (`Tag.read_any`). Empty input yields `Tag::End`.
#[must_use]
pub fn decode_tag(buf: &[u8]) -> Option<Tag> {
    if buf.is_empty() {
        return Some(Tag::End);
    }
    let mut pos = 0;
    let kind = read_u8(buf, &mut pos)?;
    if kind == TAG_END {
        return Some(Tag::End);
    }
    decode_payload(kind, buf, &mut pos, 0)
}

/// Encode plain text directly as an NBT text component (`Tag::String`).
/// Valid in Minecraft Java 1.20.3+ / 26.4.1 and accepted by Calcite `player_send`,
/// `player_kick`, `connection_disconnect`, `command_reply`, and `event_set_field`.
#[must_use]
pub fn plain_text_nbt(text: &str) -> Vec<u8> {
    encode_tag(&Tag::String(text.to_owned()))
}

/// Escape `<` as `\<` for Calcite's `text_parse` markup parser (matching `calcite.kit.Text.plain`).
#[must_use]
pub fn escape_markup(text: &str) -> String {
    text.replace('<', "\\<")
}

/// Build a `calcite_v1_command_register` argument spec compound (`calcite.kit.arg_spec`).
#[must_use]
pub fn build_arg_spec(
    name: &str,
    parser: &str,
    props: Vec<(&str, Tag)>,
    ask_server: bool,
) -> Tag {
    let mut entries = vec![
        ("name".to_owned(), Tag::String(name.to_owned())),
        ("parser".to_owned(), Tag::String(parser.to_owned())),
    ];
    if !props.is_empty() {
        entries.push(("props".to_owned(), Tag::compound(props)));
    }
    if ask_server {
        entries.push(("suggest".to_owned(), Tag::String("ask_server".to_owned())));
    }
    Tag::Compound(entries)
}

/// Build a `calcite_v1_command_register` spec compound (`calcite.kit.command_spec`).
#[must_use]
pub fn build_command_spec(
    path: &[&str],
    args: Vec<Tag>,
    optional_from: i32,
    permission: &str,
    scope: &str,
    help: &str,
) -> Vec<u8> {
    let path_tags: Vec<Tag> = path.iter().map(|w| Tag::String((*w).to_owned())).collect();
    let mut entries = vec![
        ("path".to_owned(), Tag::list(path_tags)),
        ("args".to_owned(), Tag::list(args)),
        ("optional_from".to_owned(), Tag::Int(optional_from)),
        ("scope".to_owned(), Tag::String(scope.to_owned())),
        (
            "console".to_owned(),
            Tag::Byte(if scope == "region" { 0 } else { 1 }),
        ),
    ];
    if !permission.is_empty() {
        entries.push(("permission".to_owned(), Tag::String(permission.to_owned())));
    }
    if !help.is_empty() {
        entries.push(("help".to_owned(), Tag::String(help.to_owned())));
    }
    encode_tag(&Tag::Compound(entries))
}

/// Decoded subset of `calcite_v1_connection_info`.
#[derive(Debug, Clone, Default)]
pub struct ConnectionInfo {
    pub handle: u64,
    pub protocol: i32,
    pub server_protocol: i32,
    pub server_version: String,
    pub state: i32,
    pub translated: bool,
    pub host: String,
    pub peer_ip: String,
}

#[must_use]
pub fn parse_connection_info(bytes: &[u8]) -> Option<ConnectionInfo> {
    let tag = decode_tag(bytes)?;
    if !matches!(tag, Tag::Compound(_)) {
        return None;
    }
    Some(ConnectionInfo {
        handle: tag.get_u64_handle("handle").unwrap_or(0),
        protocol: tag.get_i32("protocol").unwrap_or(0),
        server_protocol: tag.get_i32("server_protocol").unwrap_or(0),
        server_version: tag.get_str("server_version").unwrap_or_default().to_owned(),
        state: tag.get_i32("state").unwrap_or(0),
        translated: tag.get_bool("translated").unwrap_or(false),
        host: tag.get_str("host").unwrap_or_default().to_owned(),
        peer_ip: tag.get_str("peer_ip").unwrap_or_default().to_owned(),
    })
}

/// Command sender decoded from `CALL_KIND_COMMAND` invocation input (`calcite.kit.CommandInput`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandSource {
    Player(u64),
    Console,
    Rcon,
}

/// Decoded `CALL_KIND_COMMAND` invocation input (`calcite.kit.CommandInput`).
#[derive(Debug, Clone)]
pub struct CommandInput {
    pub command: String,
    pub path: Vec<String>,
    pub sender: CommandSource,
    pub args: Tag,
}

#[must_use]
pub fn parse_command_input(bytes: &[u8]) -> Option<CommandInput> {
    let tag = decode_tag(bytes)?;
    let command = tag.get_str("command")?.to_owned();
    let mut path = tag.get_string_list("path");
    if path.is_empty() {
        path.push(command.clone());
    }
    let sender = match tag.get_str("sender").unwrap_or("console") {
        "player" => CommandSource::Player(tag.get_u64_handle("player")?),
        "rcon" => CommandSource::Rcon,
        _ => CommandSource::Console,
    };
    let args = tag
        .get("args")
        .cloned()
        .unwrap_or_else(|| Tag::Compound(Vec::new()));
    Some(CommandInput {
        command,
        path,
        sender,
        args,
    })
}
