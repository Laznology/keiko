//! Strategi combo: daftar model bernama dengan urutan pencobaan.
//! Padanan open-sse/services/combo.js, ditambah strategi baru `weighted`,
//! `cheapest` dan `least-latency`.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum Strategy {
    /// Coba berurutan, pindah ke berikutnya saat gagal.
    #[default]
    Fallback,
    /// Rotasi urutan per combo dengan batas sticky.
    RoundRobin,
    /// Acak berbobot (field `weights` di konfigurasi combo).
    Weighted,
    /// Urutkan dari harga input+output termurah.
    Cheapest,
    /// Urutkan dari latensi rata-rata (EWMA) terendah.
    LeastLatency,
    /// Model router memilih anggota berdasarkan isi prompt.
    Smart,
    /// Semua anggota menjawab paralel lalu judge model menggabungkan.
    Fusion,
}

impl Strategy {
    pub fn parse(s: &str) -> Strategy {
        serde_json::from_value(serde_json::Value::String(s.to_string())).unwrap_or_default()
    }
}

/// State round-robin per combo: (indeks mulai, jumlah pemakaian beruntun).
#[derive(Debug, Default, Clone)]
pub struct RoundRobinState {
    pub start: usize,
    pub used: u32,
}

/// Menghasilkan urutan anggota untuk dicoba.
pub fn order_members(
    members: &[String],
    strategy: Strategy,
    rr: &mut RoundRobinState,
    sticky_limit: u32,
    weights: &HashMap<String, f64>,
    cost_of: &dyn Fn(&str) -> f64,
    latency_of: &dyn Fn(&str) -> f64,
) -> Vec<String> {
    if members.is_empty() {
        return vec![];
    }
    match strategy {
        Strategy::Fallback | Strategy::Smart | Strategy::Fusion => members.to_vec(),
        Strategy::RoundRobin => {
            let n = members.len();
            if rr.used >= sticky_limit.max(1) {
                rr.start = (rr.start + 1) % n;
                rr.used = 0;
            }
            rr.used += 1;
            let s = rr.start % n;
            members[s..].iter().chain(members[..s].iter()).cloned().collect()
        }
        Strategy::Weighted => {
            use rand::Rng;
            let mut pool: Vec<(String, f64)> = members
                .iter()
                .map(|m| (m.clone(), weights.get(m).copied().unwrap_or(1.0).max(0.0)))
                .collect();
            let mut out = Vec::with_capacity(pool.len());
            let mut rng = rand::thread_rng();
            while !pool.is_empty() {
                let total: f64 = pool.iter().map(|x| x.1).sum();
                let idx = if total <= 0.0 {
                    0
                } else {
                    let mut r = rng.gen::<f64>() * total;
                    let mut pick = pool.len() - 1;
                    for (i, (_, w)) in pool.iter().enumerate() {
                        if r < *w {
                            pick = i;
                            break;
                        }
                        r -= w;
                    }
                    pick
                };
                out.push(pool.remove(idx).0);
            }
            out
        }
        Strategy::Cheapest => {
            let mut v = members.to_vec();
            v.sort_by(|a, b| cost_of(a).partial_cmp(&cost_of(b)).unwrap_or(std::cmp::Ordering::Equal));
            v
        }
        Strategy::LeastLatency => {
            let mut v = members.to_vec();
            v.sort_by(|a, b| latency_of(a).partial_cmp(&latency_of(b)).unwrap_or(std::cmp::Ordering::Equal));
            v
        }
    }
}

/// Deteksi referensi melingkar pada combo bersarang.
pub fn has_cycle(name: &str, combos: &HashMap<String, Vec<String>>) -> bool {
    fn visit(n: &str, combos: &HashMap<String, Vec<String>>, stack: &mut Vec<String>) -> bool {
        if stack.iter().any(|s| s == n) {
            return true;
        }
        let Some(members) = combos.get(n) else { return false };
        stack.push(n.to_string());
        for m in members {
            if combos.contains_key(m) && visit(m, combos, stack) {
                return true;
            }
        }
        stack.pop();
        false
    }
    visit(name, combos, &mut Vec::new())
}

/// Ekspansi combo bersarang menjadi daftar model datar (tanpa duplikat).
pub fn flatten(name: &str, combos: &HashMap<String, Vec<String>>) -> Vec<String> {
    let mut out = Vec::new();
    fn go(n: &str, combos: &HashMap<String, Vec<String>>, out: &mut Vec<String>, depth: u8) {
        if depth > 8 {
            return;
        }
        match combos.get(n) {
            Some(ms) => {
                for m in ms {
                    go(m, combos, out, depth + 1)
                }
            }
            None => {
                if !out.iter().any(|x| x == n) {
                    out.push(n.to_string())
                }
            }
        }
    }
    go(name, combos, &mut out, 0);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms() -> Vec<String> {
        vec!["a".into(), "b".into(), "c".into()]
    }

    #[test]
    fn round_robin_rotates_with_sticky() {
        let mut st = RoundRobinState::default();
        let w = HashMap::new();
        let f = |_: &str| 0.0;
        let o1 = order_members(&ms(), Strategy::RoundRobin, &mut st, 2, &w, &f, &f);
        let o2 = order_members(&ms(), Strategy::RoundRobin, &mut st, 2, &w, &f, &f);
        let o3 = order_members(&ms(), Strategy::RoundRobin, &mut st, 2, &w, &f, &f);
        assert_eq!(o1[0], "a");
        assert_eq!(o2[0], "a");
        assert_eq!(o3[0], "b");
        assert_eq!(o3, vec!["b", "c", "a"]);
    }

    #[test]
    fn cheapest_sorts_by_cost() {
        let mut st = RoundRobinState::default();
        let w = HashMap::new();
        let cost = |m: &str| match m { "a" => 3.0, "b" => 1.0, _ => 2.0 };
        let lat = |_: &str| 0.0;
        assert_eq!(order_members(&ms(), Strategy::Cheapest, &mut st, 1, &w, &cost, &lat), vec!["b", "c", "a"]);
    }

    #[test]
    fn weighted_returns_all_members() {
        let mut st = RoundRobinState::default();
        let mut w = HashMap::new();
        w.insert("a".to_string(), 0.0);
        let f = |_: &str| 0.0;
        let o = order_members(&ms(), Strategy::Weighted, &mut st, 1, &w, &f, &f);
        assert_eq!(o.len(), 3);
        assert_eq!(o.last().unwrap(), "a");
    }

    #[test]
    fn cycles_and_flatten() {
        let mut c = HashMap::new();
        c.insert("x".to_string(), vec!["y".to_string(), "m1".to_string()]);
        c.insert("y".to_string(), vec!["m2".to_string(), "m1".to_string()]);
        assert!(!has_cycle("x", &c));
        assert_eq!(flatten("x", &c), vec!["m2", "m1"]);
        c.insert("y".to_string(), vec!["x".to_string()]);
        assert!(has_cycle("x", &c));
    }
}
