use super::{redis_error, Redis};
use db_core::{
    redis_address, redis_endpoint, redis_redirect, redis_slot, RedisCursor, RedisMode, RedisNode,
    RedisTopology, Result, SlotMap,
};
use redis::{
    cmd, from_redis_value, Cmd, Connection, ConnectionAddr, ConnectionInfo, ErrorKind,
    FromRedisValue, RedisConnectionInfo, Value,
};
use std::collections::HashMap;

fn node_address(host: &str, port: u16) -> Result<String> {
    let address = redis_endpoint(host, port);
    redis_address(&address)?;
    Ok(address)
}

fn decode<T: FromRedisValue>(v: &Value) -> Result<T> {
    from_redis_value(v).map_err(|_| "Redis 拓扑响应格式无效".into())
}

fn slots(reply: Vec<Vec<Value>>, source: &str) -> Result<SlotMap> {
    let mut map = SlotMap::default();
    let fallback = redis_address(source)?.0;
    for row in reply {
        let [start, end, owner, replicas @ ..] = row.as_slice() else {
            return Err("Redis 缺少槽位节点".into());
        };
        let parse = |node: &Value| -> Result<String> {
            let Value::Array(fields) = node else {
                return Err("Redis 节点格式无效".into());
            };
            let [host, port, ..] = fields.as_slice() else {
                return Err("Redis 节点缺少地址".into());
            };
            let host = decode::<Option<String>>(host)?
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| fallback.clone());
            node_address(&host, decode(port)?)
        };
        let replicas = replicas.iter().map(parse).collect::<Result<Vec<_>>>()?;
        map.add_range(decode(start)?, decode(end)?, &parse(owner)?, &replicas)?;
    }
    if !map.complete() {
        return Err("Redis 集群未覆盖全部 16384 个槽位".into());
    }
    Ok(map)
}

impl Redis {
    fn connect(&self, address: &str, db: u32, auth: bool) -> Result<Connection> {
        let (host, port) = redis_address(address)?;
        let addr = if self.tls {
            ConnectionAddr::TcpTls {
                host,
                port,
                insecure: false,
                tls_params: None,
            }
        } else {
            ConnectionAddr::Tcp(host, port)
        };
        let mut info = if auth {
            self.auth.clone()
        } else {
            RedisConnectionInfo::default()
        };
        info.db = i64::from(db);
        let client =
            redis::Client::open(ConnectionInfo { addr, redis: info }).map_err(redis_error)?;
        let connection = client
            .get_connection_with_timeout(self.timeout)
            .map_err(redis_error)?;
        connection
            .set_read_timeout(Some(self.timeout))
            .map_err(redis_error)?;
        connection
            .set_write_timeout(Some(self.timeout))
            .map_err(redis_error)?;
        Ok(connection)
    }

    pub(super) fn connection(&mut self, address: &str) -> Result<&mut Connection> {
        if !self.connections.contains_key(address) {
            let conn = self.connect(address, self.db_index, true)?;
            // Keep a bounded number of sockets even during resharding.
            if self.connections.len() >= 32 {
                self.connections.clear();
            }
            self.connections.insert(address.into(), conn);
        }
        Ok(self.connections.get_mut(address).unwrap())
    }

    fn cluster(&mut self, nodes: &[String]) -> Result<()> {
        let mut last = "未找到 Redis 集群".to_string();
        let mut seeds = nodes.to_vec();
        for n in self.primaries() {
            if !seeds.contains(&n) {
                seeds.push(n);
            }
        }
        for seed in seeds {
            let map = self
                .connection(&seed)
                .and_then(|conn| cmd("CLUSTER").arg("SLOTS").query(conn).map_err(redis_error))
                .and_then(|rows| slots(rows, &seed));
            match map {
                Ok(map) => {
                    self.primary = map.owner(0).unwrap().into();
                    self.slots = map;
                    return Ok(());
                }
                Err(e) => {
                    last = e;
                    self.connections.remove(&seed);
                }
            }
        }
        Err(format!(
            "Redis 集群发现失败，请检查 CLUSTER SLOTS 权限与节点地址（{last}）"
        ))
    }

    fn discover(&self, seed: &str, master: &str) -> Result<(Connection, String)> {
        // Sentinel always uses DB 0. Some deployments require authentication
        // only on the data nodes, others share their ACL with Sentinel.
        let mut sentinel = self.connect(seed, 0, false)?;
        let mut request = cmd("SENTINEL");
        request.arg("get-master-addr-by-name").arg(master);
        let reply: Option<(String, u16)> = match request.query(&mut sentinel) {
            Err(e)
                if matches!(e.code(), Some("NOAUTH" | "NOPERM"))
                    && self.auth.password.is_some() =>
            {
                sentinel = self.connect(seed, 0, true)?;
                request.query(&mut sentinel).map_err(redis_error)?
            }
            r => r.map_err(redis_error)?,
        };
        let (host, port) = reply.ok_or("哨兵未找到指定主节点名")?;
        Ok((sentinel, node_address(&host, port)?))
    }

    fn sentinel(&mut self, nodes: &[String], master: &str, topology: bool) -> Result<()> {
        let mut last = "未找到可用哨兵".to_string();
        for seed in nodes {
            let (mut sentinel, address) = match self.discover(seed, master) {
                Ok(v) => v,
                Err(e) => {
                    last = e;
                    continue;
                }
            };
            let check = |conn: &mut Connection| -> Result<()> {
                let role: Vec<Value> = cmd("ROLE").query(conn).map_err(redis_error)?;
                if role.first().map(decode::<String>).transpose()?.as_deref() != Some("master") {
                    return Err("哨兵返回的节点已非主节点，可能正在故障转移".into());
                }
                Ok(())
            };
            let cached = self.connections.contains_key(&address);
            let mut verified = self.connection(&address).and_then(check);
            if verified.is_err() && cached {
                self.connections.remove(&address);
                verified = self.connection(&address).and_then(check);
            }
            if let Err(e) = verified {
                last = e;
                self.connections.remove(&address);
                continue;
            }
            self.connections.retain(|k, _| k == &address);
            self.primary = address.clone();
            if topology {
                let mut report = RedisTopology::default();
                report
                    .nodes
                    .push(RedisNode::new(address.clone(), "master", None));
                let replicas: redis::RedisResult<Vec<HashMap<String, String>>> = cmd("SENTINEL")
                    .arg("replicas")
                    .arg(master)
                    .query(&mut sentinel);
                match replicas {
                    Ok(rows) => {
                        for row in rows {
                            let Some(port) = row.get("port").and_then(|n| n.parse().ok()) else {
                                continue;
                            };
                            if let Some(ip) = row.get("ip") {
                                report.nodes.push(RedisNode::new(
                                    node_address(ip, port)?,
                                    "replica",
                                    Some(address.clone()),
                                ));
                            }
                        }
                    }
                    Err(_) => report
                        .warnings
                        .push("无法列出从节点，请检查 SENTINEL REPLICAS 权限和版本".into()),
                }
                for seed in nodes {
                    report
                        .nodes
                        .push(RedisNode::new(seed.clone(), "sentinel", None));
                }
                self.slots.topology = report;
            }
            return Ok(());
        }
        Err(format!("Redis 哨兵发现或 ROLE 校验失败（{last}）"))
    }

    // Re-check Sentinel before every logical operation, including reads on a
    // pooled connection that may still be connected to a demoted replica.
    pub(super) fn prepare(&mut self, topology: bool, refresh: bool) -> Result<()> {
        match self.mode.clone() {
            RedisMode::Standalone => {
                let address = self.primary.clone();
                let _: String = cmd("PING")
                    .query(self.connection(&address)?)
                    .map_err(redis_error)?;
                if topology {
                    let role: redis::RedisResult<Vec<Value>> =
                        cmd("ROLE").query(self.connection(&address)?);
                    let role = role
                        .ok()
                        .and_then(|v| v.first().and_then(|v| decode::<String>(v).ok()));
                    let role = match role.as_deref() {
                        Some("slave") => "replica",
                        Some("master") => "master",
                        _ => "standalone",
                    };
                    self.slots.topology.nodes = vec![RedisNode::new(address, role, None)];
                }
                Ok(())
            }
            RedisMode::Cluster { nodes } if topology || refresh || !self.slots.complete() => {
                self.cluster(&nodes)
            }
            RedisMode::Cluster { .. } => Ok(()),
            RedisMode::Sentinel { nodes, master } => self.sentinel(&nodes, &master, topology),
        }
    }

    pub(super) fn primaries(&self) -> Vec<String> {
        if !matches!(self.mode, RedisMode::Cluster { .. }) {
            return vec![self.primary.clone()];
        }
        let mut nodes = self
            .slots
            .topology
            .nodes
            .iter()
            .filter(|n| n.role == "master")
            .map(|n| n.address.clone())
            .collect::<Vec<_>>();
        nodes.sort();
        nodes
    }

    pub(super) fn scan_page(
        &mut self,
        cursor: &RedisCursor,
        pattern: &str,
        count: u32,
    ) -> Result<(RedisCursor, Vec<(String, String)>)> {
        let nodes = self.primaries();
        let (name, mut offset) = cursor.parts()?;
        // A cursor selects a known primary only. Never dial a client-provided address.
        let mut i = if let Some(name) = name {
            nodes
                .iter()
                .position(|n| n == name)
                .ok_or("Redis 主节点已变化，请重新搜索")?
        } else {
            0
        };
        let mut keys = vec![];
        // COUNT is a hint. Preserve every item in a batch, including overshoot.
        for _ in 0..16 {
            let node = &nodes[i];
            let (next, batch): (u64, Vec<String>) = cmd("SCAN")
                .arg(offset)
                .arg("MATCH")
                .arg(pattern)
                .arg("COUNT")
                .arg((count as usize).saturating_sub(keys.len()).max(1))
                .query(self.connection(node)?)
                .map_err(redis_error)?;
            keys.extend(batch.into_iter().map(|k| (k, node.clone())));
            offset = next;
            if offset == 0 {
                i += 1;
            }
            if i == nodes.len() {
                return Ok((RedisCursor::Number(0), keys));
            }
            if offset != 0 || keys.len() >= count as usize {
                break;
            }
        }
        let cursor = if matches!(self.mode, RedisMode::Cluster { .. }) {
            RedisCursor::Token(format!("{}|{offset}", nodes[i]))
        } else {
            RedisCursor::numeric(offset)
        };
        Ok((cursor, keys))
    }

    pub(super) fn routed<T: FromRedisValue>(&mut self, key: &str, request: &Cmd) -> Result<T> {
        let cluster = matches!(self.mode, RedisMode::Cluster { .. });
        let mut address = self
            .slots
            .owner(redis_slot(key.as_bytes()))
            .unwrap_or(&self.primary)
            .to_owned();
        let mut ask = false;
        for attempt in 0..5 {
            let conn = self.connection(&address)?;
            if ask {
                cmd("ASKING").query::<()>(conn).map_err(redis_error)?;
            }
            match request.query(conn) {
                Ok(value) => return Ok(value),
                Err(e) if cluster && matches!(e.kind(), ErrorKind::Moved | ErrorKind::Ask) => {
                    let message = format!(
                        "{} {}",
                        e.code().unwrap_or_default(),
                        e.detail().unwrap_or_default()
                    );
                    let redirect =
                        redis_redirect(&message, &address).ok_or("Redis 重定向地址无效")?;
                    ask = redirect.ask;
                    address = redirect.address;
                    if !ask {
                        self.slots.moved(redirect.slot, &address);
                    }
                }
                Err(e)
                    if attempt == 0
                        && e.kind() == ErrorKind::ReadOnly
                        && matches!(self.mode, RedisMode::Sentinel { .. }) =>
                {
                    self.prepare(false, false)?;
                    address = self.primary.clone();
                }
                Err(e) => return Err(redis_error(e)),
            }
        }
        Err("Redis 重定向次数超限，请刷新拓扑".into())
    }
}
