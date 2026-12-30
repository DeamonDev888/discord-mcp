//! Persistance JSON (`data/`), au format des fichiers de la version Node.

use crate::{Result, js};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use tokio::{fs, sync::Mutex};

pub const CUSTOM_BUTTONS: &str = "buttons.json";
pub const PERSISTENT_BUTTONS: &str = "persistent-buttons.json";
pub const CUSTOM_MENUS: &str = "menus.json";
pub const PERSISTENT_MENUS: &str = "persistent-menus.json";

/// Tous les accès passent par un verrou unique : lire-modifier-écrire reste atomique.
pub struct Store {
    dir: PathBuf,
    lock: Mutex<()>,
}

impl Store {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir, lock: Mutex::new(()) }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Contenu d'un fichier, ou `default` s'il n'existe pas.
    pub async fn load(&self, file: &str, default: Value) -> Result<Value> {
        let _guard = self.lock.lock().await;
        self.read(file, default).await
    }

    pub async fn save(&self, file: &str, data: &Value) -> Result<()> {
        let _guard = self.lock.lock().await;
        self.write(file, data).await
    }

    /// Lit, modifie et réécrit un fichier sous un seul verrou.
    pub async fn update<T>(&self, file: &str, default: Value, f: impl FnOnce(&mut Value) -> T) -> Result<T> {
        let _guard = self.lock.lock().await;
        let mut data = self.read(file, default).await?;
        let out = f(&mut data);
        self.write(file, &data).await?;
        Ok(out)
    }

    /// Élément d'un fichier-tableau par `id`.
    pub async fn find(&self, file: &str, id: &str) -> Result<Option<Value>> {
        let list = self.load(file, json!([])).await?;
        // Le dernier doublon gagne, comme dans la Map de la version Node.
        Ok(list.as_array().and_then(|a| a.iter().rev().find(|e| e["id"] == id).cloned()))
    }

    /// Ajoute ou remplace un élément par `id`. `updatedAt` est posé ici.
    pub async fn upsert(&self, file: &str, mut item: Value) -> Result<()> {
        item["updatedAt"] = json!(js::iso_now());
        self.update(file, json!([]), move |data| {
            if !data.is_array() {
                *data = json!([]);
            }
            let list = data.as_array_mut().expect("tableau garanti ci-dessus");
            match list.iter_mut().find(|e| e["id"] == item["id"]) {
                Some(slot) => *slot = item,
                None => list.push(item),
            }
        })
        .await
    }

    async fn read(&self, file: &str, default: Value) -> Result<Value> {
        let path = self.dir.join(file);
        let raw = match fs::read_to_string(&path).await {
            Ok(raw) => raw,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(default),
            Err(e) => return Err(e.into()),
        };
        match serde_json::from_str(&raw) {
            Ok(v) => Ok(v),
            Err(e) => {
                tracing::error!("{file} illisible ({e}), lecture de la sauvegarde");
                let backup = fs::read_to_string(self.dir.join(format!("{file}.bak"))).await;
                // Sans sauvegarde valide, on échoue : écraser le fichier perdrait les données.
                backup
                    .ok()
                    .and_then(|b| serde_json::from_str(&b).ok())
                    .ok_or_else(|| format!("{file} est corrompu et sans sauvegarde valide").into())
            }
        }
    }

    async fn write(&self, file: &str, data: &Value) -> Result<()> {
        fs::create_dir_all(&self.dir).await?;
        let path = self.dir.join(file);
        // On ne sauvegarde que du JSON valide, pour ne pas écraser un bon .bak.
        if let Ok(old) = fs::read(&path).await
            && serde_json::from_slice::<serde::de::IgnoredAny>(&old).is_ok()
        {
            fs::write(self.dir.join(format!("{file}.bak")), old).await?;
        }
        let tmp = self.dir.join(format!("{file}.tmp"));
        fs::write(&tmp, serde_json::to_string_pretty(data)?).await?;
        fs::rename(&tmp, &path).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn upsert_puis_recuperation() {
        let dir = std::env::temp_dir().join(format!("discord-mcp-store-{}", std::process::id()));
        let s = Store::new(dir.clone());
        s.upsert("x.json", json!({"id": "a", "n": 1})).await.unwrap();
        s.upsert("x.json", json!({"id": "a", "n": 2})).await.unwrap();
        assert_eq!(s.load("x.json", json!([])).await.unwrap().as_array().unwrap().len(), 1);
        assert_eq!(s.find("x.json", "a").await.unwrap().unwrap()["n"], 2);
        std::fs::write(dir.join("x.json"), "{cassé").unwrap();
        assert_eq!(s.find("x.json", "a").await.unwrap().unwrap()["n"], 1);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
