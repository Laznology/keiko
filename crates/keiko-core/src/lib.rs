//! keiko-core: logika murni (tanpa I/O) yang dipakai gateway.
//!
//! Padanan modul di 9router asli:
//! - `catalog`   ↔ open-sse/providers/registry/*.js
//! - `model`     ↔ open-sse/services/model.js, src/sse/services/model.js
//! - `errors`    ↔ open-sse/config/errorConfig.js + services/accountFallback.js
//! - `combo`     ↔ open-sse/services/combo.js
//! - `pricing`   ↔ open-sse/providers/pricing.js
//! - `usage`     ↔ open-sse/services/usage/
//! - `translate` ↔ open-sse/translator/
//! - `rtk`       ↔ open-sse/rtk/
//! - `sse`       ↔ utilitas parsing SSE di open-sse/utils/
//! - `tokens`    ↔ penghitung token untuk kalkulator (tambahan keiko)

pub mod catalog;
pub mod combo;
pub mod errors;
pub mod meta;
pub mod model;
pub mod pricing;
pub mod reasoning;
pub mod rtk;
pub mod sse;
pub mod tokens;
pub mod translate;
pub mod usage;

pub use translate::Format;
pub use usage::Usage;
