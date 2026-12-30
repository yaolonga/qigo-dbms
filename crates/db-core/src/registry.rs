use crate::{Profile, Result};
use std::{collections::HashMap, fs, path::PathBuf};

/// Extension point for an OS keychain. No secret is part of the profile JSON.
pub trait SecretStore {
    fn get(&self, id: &str) -> Result<Option<String>>;
    fn set(&mut self, id: &str, password: Option<String>) -> Result<()>;
}

#[derive(Default)]
pub struct SessionSecrets(HashMap<String, String>);

impl SecretStore for SessionSecrets {
    fn get(&self, id: &str) -> Result<Option<String>> {
        Ok(self.0.get(id).cloned())
    }

    fn set(&mut self, id: &str, password: Option<String>) -> Result<()> {
        self.0.remove(id);
        if let Some(value) = password {
            self.0.insert(id.to_string(), value);
        }
        Ok(())
    }
}

pub struct Registry<S = SessionSecrets> {
    path: PathBuf,
    profiles: Vec<Profile>,
    secrets: S,
}

impl<S: SecretStore> Registry<S> {
    pub fn open(path: PathBuf, secrets: S) -> Result<Self> {
        let profiles: Vec<Profile> = match fs::read(&path) {
            Ok(data) => {
                serde_json::from_slice(&data).map_err(|e| format!("连接文件格式错误：{e}"))?
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e.to_string()),
        };
        for profile in &profiles {
            profile.validate()?;
        }
        Ok(Self {
            path,
            profiles,
            secrets,
        })
    }

    pub fn list(&self) -> &[Profile] {
        &self.profiles
    }

    pub fn resolve(&self, id: &str) -> Result<(Profile, Option<String>)> {
        let profile = self
            .profiles
            .iter()
            .find(|p| p.id == id)
            .ok_or("连接不存在")?;
        Ok((profile.clone(), self.secrets.get(id)?))
    }

    fn persist(&mut self, next: Vec<Profile>) -> Result<()> {
        let dir = self.path.parent().ok_or("无效的连接文件路径")?;
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
        serde_json::to_writer_pretty(&mut tmp, &next).map_err(|e| e.to_string())?;
        tmp.as_file().sync_all().map_err(|e| e.to_string())?;
        tmp.persist(&self.path).map_err(|e| e.to_string())?;
        self.profiles = next;
        Ok(())
    }

    pub fn save(&mut self, profile: Profile, password: Option<String>) -> Result<()> {
        profile.validate()?;
        let mut next = self.profiles.clone();
        let id = profile.id.clone();
        let mut secret = password;
        if let Some(old) = next.iter_mut().find(|p| p.id == id) {
            // Never silently forward a session password to a changed endpoint.
            if secret.is_none()
                && (old.driver, &old.host, old.port, &old.user, old.tls)
                    == (
                        profile.driver,
                        &profile.host,
                        profile.port,
                        &profile.user,
                        profile.tls,
                    )
            {
                secret = self.secrets.get(&id)?;
            }
            *old = profile;
        } else {
            next.push(profile);
        }
        self.persist(next)?;
        self.secrets.set(&id, secret.filter(|s| !s.is_empty()))
    }

    pub fn delete(&mut self, id: &str) -> Result<()> {
        let mut next = self.profiles.clone();
        next.retain(|p| p.id != id);
        if next.len() == self.profiles.len() {
            return Err("连接不存在".into());
        }
        self.persist(next)?;
        self.secrets.set(id, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crud_session_only_and_endpoint_change() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app/connections.json");
        let open = || Registry::open(path.clone(), SessionSecrets::default()).unwrap();
        let mut registry = open();
        let mut p = Profile {
            id: "1".into(),
            name: "测试".into(),
            driver: crate::Driver::Mysql,
            host: "localhost".into(),
            port: 3306,
            user: "test".into(),
            database: "".into(),
            tls: true,
        };
        registry
            .save(p.clone(), Some("仅内存占位文本".into()))
            .unwrap();
        let json = fs::read_to_string(&path).unwrap();
        assert!(!json.contains("password") && !json.contains("占位"));
        assert!(open().resolve("1").unwrap().1.is_none());
        p.name = "新名称".into();
        registry.save(p.clone(), None).unwrap();
        assert!(registry.resolve("1").unwrap().1.is_some());
        assert_eq!(open().list(), &[p.clone()]);
        p.host = "other".into();
        registry.save(p, None).unwrap();
        assert!(registry.resolve("1").unwrap().1.is_none());
        registry.delete("1").unwrap();
        assert!(open().list().is_empty());
    }

    #[test]
    fn corrupt_file_is_not_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("connections.json");
        fs::write(&path, "{").unwrap();
        assert!(Registry::open(path.clone(), SessionSecrets::default()).is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), "{");
    }
}
