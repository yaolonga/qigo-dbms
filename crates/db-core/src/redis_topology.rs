//! Non-secret Redis settings and deterministic cluster routing.
use crate::{registry::is_single_host, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "lowercase", deny_unknown_fields)]
pub enum RedisMode {
    #[default]
    Standalone,
    Cluster {
        nodes: Vec<String>,
    },
    Sentinel {
        nodes: Vec<String>,
        master: String,
    },
}

impl RedisMode {
    pub fn standalone(&self) -> bool {
        matches!(self, Self::Standalone)
    }

    pub fn validate(&self, db: u32) -> Result<()> {
        let nodes = match self {
            Self::Standalone => return Ok(()),
            Self::Cluster { nodes } => {
                if db != 0 {
                    return Err("Redis 集群仅支持 DB 0".into());
                }
                nodes
            }
            Self::Sentinel { nodes, master } => {
                if master.is_empty()
                    || master.len() > 256
                    || !master
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                {
                    return Err("哨兵主节点名仅支持字母、数字、点、下划线和短横线".into());
                }
                nodes
            }
        };
        if nodes.is_empty() || nodes.len() > 64 {
            return Err("请填写 1 到 64 个 Redis 节点".into());
        }
        let mut unique = HashSet::new();
        for node in nodes {
            if !unique.insert(redis_address(node)?) {
                return Err("Redis 节点重复".into());
            }
        }
        Ok(())
    }
}

pub fn redis_address(address: &str) -> Result<(String, u16)> {
    let invalid = "Redis 节点须填写 主机:端口，不能含账号、密码或连接串";
    let (host, port) = address.rsplit_once(':').ok_or(invalid)?;
    if host.is_empty()
        || host.len() > 255
        || !is_single_host(host)
        || host.contains(['@', '/', '|'])
        || !port.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(invalid.into());
    }
    let host = host.trim_start_matches('[').trim_end_matches(']');
    Ok((
        host.into(),
        port.parse::<u16>().ok().filter(|n| *n > 0).ok_or(invalid)?,
    ))
}

pub fn redis_endpoint(host: &str, port: u16) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

pub fn crc16_xmodem(bytes: &[u8]) -> u16 {
    let mut crc = 0u16;
    for byte in bytes {
        crc ^= u16::from(*byte) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x1021
            } else {
                crc << 1
            };
        }
    }
    crc
}

pub fn redis_slot(key: &[u8]) -> u16 {
    let tag = key.iter().position(|&c| c == b'{').and_then(|i| {
        let rest = &key[i + 1..];
        rest.iter()
            .position(|&c| c == b'}')
            .filter(|&j| j > 0)
            .map(|j| &rest[..j])
    });
    crc16_xmodem(tag.unwrap_or(key)) % 16384
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct RedisNode {
    pub address: String,
    pub role: String,
    pub primary: Option<String>,
    pub slots: Vec<(u16, u16)>,
}

impl RedisNode {
    pub fn new(address: String, role: &str, primary: Option<String>) -> Self {
        Self {
            address,
            role: role.into(),
            primary,
            slots: vec![],
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct RedisTopology {
    pub nodes: Vec<RedisNode>,
    pub warnings: Vec<String>,
}

#[derive(Default)]
pub struct SlotMap {
    pub topology: RedisTopology,
    // Index into the topology, one entry per slot. Redirects only change one slot.
    owners: Vec<Option<usize>>,
}

impl SlotMap {
    fn node(&mut self, address: &str, primary: Option<&str>) -> usize {
        let nodes = &mut self.topology.nodes;
        if let Some(index) = nodes
            .iter()
            .position(|n| n.address == address && n.primary.as_deref() == primary)
        {
            return index;
        }
        nodes.push(RedisNode::new(
            address.into(),
            if primary.is_some() {
                "replica"
            } else {
                "master"
            },
            primary.map(str::to_owned),
        ));
        nodes.len() - 1
    }

    pub fn add_range(
        &mut self,
        first: u16,
        last: u16,
        master: &str,
        replicas: &[String],
    ) -> Result<()> {
        if first > last || last >= 16384 {
            return Err("Redis 槽位范围错误".into());
        }
        self.owners.resize(16384, None);
        let range = first as usize..=last as usize;
        if self.owners[range.clone()].iter().any(Option::is_some) {
            return Err("Redis 槽位范围重叠".into());
        }
        let index = self.node(master, None);
        self.owners[range].fill(Some(index));
        self.topology.nodes[index].slots.push((first, last));
        for replica in replicas {
            self.node(replica, Some(master));
        }
        Ok(())
    }

    pub fn owner(&self, slot: u16) -> Option<&str> {
        let index = (*self.owners.get(slot as usize)?)?;
        Some(&self.topology.nodes[index].address)
    }

    pub fn moved(&mut self, slot: u16, address: &str) {
        if self.owner(slot) == Some(address) || slot as usize >= self.owners.len() {
            return;
        }
        let index = self.node(address, None);
        if let Some(owner) = self.owners.get_mut(slot as usize) {
            *owner = Some(index);
        }
    }

    pub fn complete(&self) -> bool {
        self.owners.len() == 16384 && self.owners.iter().all(Option::is_some)
    }
}

#[derive(Debug, PartialEq)]
pub struct RedisRedirect {
    pub ask: bool,
    pub slot: u16,
    pub address: String,
}

pub fn redis_redirect(message: &str, source: &str) -> Option<RedisRedirect> {
    let mut parts = message.split_ascii_whitespace();
    let ask = match parts.next()? {
        "MOVED" => false,
        "ASK" => true,
        _ => return None,
    };
    let slot = parts.next()?.parse::<u16>().ok()?;
    let address = parts.next()?;
    if parts.next().is_some() || slot >= 16384 {
        return None;
    }
    let address = if let Some(port) = address.strip_prefix(':').filter(|s| !s.contains(':')) {
        redis_endpoint(&redis_address(source).ok()?.0, port.parse().ok()?)
    } else {
        address.to_owned()
    };
    let (host, port) = redis_address(&address).ok()?;
    Some(RedisRedirect {
        ask,
        slot,
        address: redis_endpoint(&host, port),
    })
}

// Cluster cursors are stateless and can resume on any pooled session. Never
// round a server's unsigned 64-bit cursor through a JS number.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum RedisCursor {
    Number(u64),
    Token(String),
}
impl RedisCursor {
    pub fn numeric(n: u64) -> Self {
        if n > (1 << 53) - 1 {
            Self::Token(n.to_string())
        } else {
            Self::Number(n)
        }
    }
    pub fn value_cursor(&self) -> Result<u64> {
        let (address, cursor) = self.parts()?;
        if address.is_some() {
            return Err("值游标不能包含节点".into());
        }
        Ok(cursor)
    }

    pub fn parts(&self) -> Result<(Option<&str>, u64)> {
        match self {
            Self::Number(n) => Ok((None, *n)),
            Self::Token(s) if s.len() <= 300 => {
                let (node, number) = if let Some((addr, n)) = s.split_once('|') {
                    redis_address(addr)?;
                    (Some(addr), n)
                } else {
                    (None, s.as_str())
                };
                Ok((node, number.parse().map_err(|_| "Redis 游标无效")?))
            }
            _ => Err("Redis 游标无效".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn crc16_reference() {
        assert_eq!(crc16_xmodem(b"123456789"), 0x31c3);
        assert_eq!(redis_slot(b"foo"), 12182);
    }
    #[test]
    fn first_nonempty_tag_or_whole_key() {
        assert_eq!(redis_slot(b"x{foo}{bar}"), redis_slot(b"foo"));
        for key in [b"x{}{foo}".as_slice(), b"x{foo", b"{}"] {
            assert_eq!(redis_slot(key), crc16_xmodem(key) % 16384);
        }
        assert_eq!(redis_slot(b"a{{b}z"), redis_slot(b"{b"));
    }
    #[test]
    fn range_boundaries_and_movement() {
        let mut map = SlotMap::default();
        map.add_range(0, 100, "a:1", &["c:3".into()]).unwrap();
        assert!(map.add_range(100, 102, "a:1", &[]).is_err());
        assert!(map.add_range(101, 16384, "b:2", &[]).is_err());
        assert_eq!(map.owner(101), None);
        map.add_range(101, 16383, "b:2", &[]).unwrap();
        assert!(map.complete());
        assert_eq!(map.owner(100), Some("a:1"));
        assert_eq!(map.owner(16383), Some("b:2"));
        map.moved(100, "b:2");
        assert_eq!(map.owner(100), Some("b:2"));
        assert_eq!(map.owner(99), Some("a:1"));
    }
    #[test]
    fn moved_ask_ipv6_and_bad_targets() {
        let parse = |s| redis_redirect(s, "cache:6379");
        assert_eq!(
            parse("MOVED 12 [::1]:7001").unwrap(),
            RedisRedirect {
                ask: false,
                slot: 12,
                address: "[::1]:7001".into()
            }
        );
        assert_eq!(parse("ASK 0 :7002").unwrap().address, "cache:7002");
        for s in [
            "ASK 1 a:0",
            "MOVED 16384 a:2",
            "MOVED 1 a@b:2",
            "ASK 1 a:2 extra",
            "X 5 a:2",
        ] {
            assert!(parse(s).is_none());
        }
    }
    #[test]
    fn mode_validation_and_cursor_precision() {
        let mode = RedisMode::Cluster {
            nodes: vec!["node:6379".into()],
        };
        assert!(mode.validate(0).is_ok());
        assert!(mode.validate(1).is_err());
        for bad in [
            "redis://host:1",
            "host:1/2",
            "host:65536",
            "user@host:4",
            "a,b:1",
            "a|b:1",
        ] {
            assert!(redis_address(bad).is_err());
        }
        let c = RedisCursor::numeric(u64::MAX);
        assert_eq!(c.parts().unwrap(), (None, u64::MAX));
        assert!(serde_json::to_string(&c).unwrap().starts_with('"'));
    }
}
