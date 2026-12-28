//! Katalog provider dan model.
//!
//! Data bawaan diambil secara statis dari registry 9router asli
//! (`scripts/extract-catalog.mjs` → `catalog/providers.json`). Provider kustom
//! ("provider node" di 9router) dan model kustom (custom deployed models)
//! ditambahkan saat runtime dari database.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use crate::meta::{MetaTable, ModelMeta};
use crate::translate::Format;

pub const EMBEDDED_PROVIDERS: &str = include_str!("../../../catalog/providers.json");

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelDef {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_kind")]
    pub kind: String,
    /// Jendela konteks (opsional, terutama untuk model kustom).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<i64>,
    /// true bila model ini berasal dari database (custom deployed model).
    #[serde(default)]
    pub custom: bool,
    /// Context, modalitas dan reasoning dari `catalog/model_meta.json`; `None` bila sumbernya tidak punya.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<ModelMeta>,
}

impl ModelDef {
    /// Context window: nilai yang diisi admin menang atas sumber metadata.
    pub fn context(&self) -> Option<i64> {
        self.context_window.or_else(|| self.meta.as_ref().and_then(|m| m.context))
    }
}

fn default_kind() -> String {
    "llm".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderDef {
    pub id: String,
    #[serde(default)]
    pub alias: Option<String>,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub website: Option<String>,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub auth_type: String,
    #[serde(default)]
    pub priority: i64,
    #[serde(default)]
    pub has_free: bool,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default = "default_format")]
    pub format: String,
    #[serde(default)]
    pub headers: HashMap<String, String>,
    #[serde(default)]
    pub service_kinds: Vec<String>,
    #[serde(default)]
    pub models: Vec<ModelDef>,
    /// true untuk provider node buatan pengguna.
    #[serde(default)]
    pub custom: bool,
}

fn default_format() -> String {
    "openai".into()
}

impl ProviderDef {
    pub fn wire_format(&self) -> Format {
        Format::from_provider_str(&self.format)
    }
    /// Provider yang formatnya bisa dilayani port ini. Base URL bertemplat
    /// (mis. `{region}` milik Bedrock) butuh auth khusus yang belum diporting.
    pub fn is_supported(&self) -> bool {
        self.wire_format().is_supported_upstream() && self.base_url.as_deref().map(|u| !u.contains('{')).unwrap_or(false)
    }
}

#[derive(Debug, Clone, Default)]
pub struct Catalog {
    providers: Vec<ProviderDef>,
    index: HashMap<String, usize>,
    meta: MetaTable,
}

impl Catalog {
    pub fn from_json(s: &str) -> Result<Self, serde_json::Error> {
        let providers: Vec<ProviderDef> = serde_json::from_str(s)?;
        let mut c = Catalog::default();
        for p in providers {
            c.insert(p, false);
        }
        Ok(c)
    }

    pub fn embedded() -> Self {
        let mut c = Self::from_json(EMBEDDED_PROVIDERS).expect("catalog/providers.json valid");
        c.attach_meta(MetaTable::embedded());
        c
    }

    /// Pasang metadata ke tiap model bawaan, lalu simpan tabelnya untuk model kustom.
    pub fn attach_meta(&mut self, table: MetaTable) {
        for p in &mut self.providers {
            for m in &mut p.models {
                m.meta = table.exact(&p.id, &m.id).cloned().or_else(|| table.by_family(&m.id));
            }
        }
        self.meta = table;
    }

    /// Sumber metadata model yang dipakai katalog ini.
    pub fn meta_source(&self) -> &crate::meta::MetaSource {
        &self.meta.source
    }

    /// Metadata model menurut provider dan id; model di luar katalog memakai keluarganya.
    pub fn model_meta(&self, provider: &str, model: &str) -> Option<ModelMeta> {
        match self.get(provider).and_then(|p| p.models.iter().find(|m| m.id == model)) {
            Some(m) => m.meta.clone(),
            None => self.meta.by_family(model),
        }
    }

    fn insert(&mut self, p: ProviderDef, allow_override: bool) -> bool {
        let keys: Vec<String> = std::iter::once(p.id.clone())
            .chain(p.alias.clone())
            .chain(p.aliases.clone())
            .map(|k| k.to_lowercase())
            .collect();
        if !allow_override && self.index.contains_key(&p.id.to_lowercase()) {
            return false;
        }
        let idx = self.providers.len();
        self.providers.push(p);
        for k in keys {
            self.index.entry(k).or_insert(idx);
        }
        true
    }

    /// Tambah provider node kustom. Prefix bawaan tidak boleh ditimpa
    /// (sama seperti 9router asli). Mengembalikan false bila bentrok.
    pub fn add_custom(&mut self, mut p: ProviderDef) -> bool {
        if self.index.contains_key(&p.id.to_lowercase()) {
            return false;
        }
        p.custom = true;
        self.insert(p, false)
    }

    /// Tambah model kustom pada provider yang sudah ada.
    pub fn add_custom_model(&mut self, provider: &str, m: ModelDef) -> bool {
        match self.index.get(&provider.to_lowercase()).copied() {
            Some(i) => {
                let p = &mut self.providers[i];
                p.models.retain(|x| x.id != m.id);
                let meta = m.meta.clone().or_else(|| self.meta.by_family(&m.id));
                p.models.push(ModelDef { custom: true, meta, ..m });
                true
            }
            None => false,
        }
    }

    pub fn get(&self, key: &str) -> Option<&ProviderDef> {
        self.index.get(&key.to_lowercase()).map(|i| &self.providers[*i])
    }

    /// Model milik satu provider untuk diubah, mis. menyesuaikan metadata dengan aturan executor-nya.
    pub fn models_mut(&mut self, key: &str) -> Option<&mut Vec<ModelDef>> {
        let i = *self.index.get(&key.to_lowercase())?;
        Some(&mut self.providers[i].models)
    }

    pub fn providers(&self) -> &[ProviderDef] {
        &self.providers
    }

    pub fn model_count(&self) -> usize {
        self.providers.iter().map(|p| p.models.len()).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_catalog_is_large() {
        let c = Catalog::embedded();
        assert!(c.providers().len() >= 35, "providers: {}", c.providers().len());
        assert!(c.model_count() > 500);
        assert!(c.get("openrouter").is_some());
        assert!(c.get("anthropic").is_some());
    }

    #[test]
    fn custom_cannot_override_builtin() {
        let mut c = Catalog::embedded();
        let p = ProviderDef {
            id: "openai".into(),
            alias: None,
            aliases: vec![],
            name: "x".into(),
            website: None,
            color: None,
            category: "custom".into(),
            auth_type: "apikey".into(),
            priority: 0,
            has_free: false,
            base_url: Some("http://x".into()),
            format: "openai".into(),
            headers: Default::default(),
            service_kinds: vec![],
            models: vec![],
            custom: false,
        };
        assert!(!c.add_custom(p.clone()));
        let mut p2 = p;
        p2.id = "mylab".into();
        assert!(c.add_custom(p2));
        assert!(c.get("mylab").unwrap().custom);
        assert!(c.add_custom_model(
            "mylab",
            ModelDef { id: "llama-70b".into(), name: "L".into(), kind: "llm".into(), context_window: Some(8192), custom: false, meta: None }
        ));
        assert!(c.get("mylab").unwrap().models[0].custom);
    }
}
