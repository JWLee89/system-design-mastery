//! Relational generators: users, products, orders, order-items.
use super::args::Args;
use super::data::*;
use super::open;
use super::rng::{Dist, Rng, Scramble, cumulative};
use std::fmt::Write as _;
use std::io::Write;

type W = Option<Box<dyn Write>>;

const SALT_USER: u64 = 1;
const SALT_PRODUCT: u64 = 2;
const SALT_PRICE: u64 = 3;
const SALT_ORDER: u64 = 4;
const SALT_LINES: u64 = 5;

fn skew(a: &Args, key: &str, default: &str, n: u64) -> Result<Dist, String> {
    Dist::parse(a.str(key).unwrap_or(default), n, false)
}

/// Pick an id in 1..=n: sample a rank, scatter it so hot ids are not the lowest ids.
fn pick(d: &Dist, sc: &Scramble, r: &mut Rng) -> u64 {
    1 + sc.permute(d.sample(r) - 1)
}

fn range(a: &Args) -> Result<(i64, i64), String> {
    let (since, until) = (a.time("since", "2020-01-01")?, a.time("until", "2026-01-01")?);
    if until <= since {
        return Err("usage: --until must be after --since".into());
    }
    Ok((since, until))
}

pub fn users(a: &Args, w: W) -> Result<(), String> {
    let cskew = Dist::parse(a.str("country-skew").unwrap_or("zipf:1.1"), COUNTRIES.len() as u64, false)?;
    let (since, until) = range(a)?;
    let (mut s, c) = open(
        a,
        &["id", "username", "email", "country", "plan", "created_at", "last_login_at", "is_active"],
        "users",
        1000,
        w,
    )?;
    let plans = cumulative(&[90, 9, 1]);
    const PLAN: [&str; 3] = ["free", "pro", "enterprise"];
    let mut t = String::new();
    for id in c.start_id..c.start_id.saturating_add(c.count) {
        let mut r = Rng::keyed(c.seed, SALT_USER, id);
        let f = FIRST_NAMES[r.below(FIRST_NAMES.len() as u64) as usize];
        let l = LAST_NAMES[r.below(LAST_NAMES.len() as u64) as usize];
        let dom = EMAIL_DOMAINS[r.below(EMAIL_DOMAINS.len() as u64) as usize];
        let country = COUNTRIES[(cskew.sample(&mut r) - 1) as usize];
        let plan = PLAN[r.weighted(&plans)];
        let created = since + r.below((until - since) as u64) as i64;
        let login = created + r.below((until - created) as u64 + 1) as i64;
        let active = r.chance(0.85);
        s.row_start();
        s.uint(id);
        t.clear();
        let _ = write!(t, "{f}_{l}{id}");
        s.str(&t);
        t.clear();
        let _ = write!(t, "{f}.{l}{id}@{dom}");
        s.str(&t);
        s.str(country);
        s.str(plan);
        s.ts(created);
        s.ts(login);
        s.bool(active);
        s.row_end();
        if s.failed() {
            break;
        }
    }
    s.finish().map(|_| ())
}

fn product_price(seed: u64, id: u64) -> i64 {
    (Rng::keyed(seed, SALT_PRICE, id).lognormal(2500.0, 1.0) as i64).clamp(99, 5_000_000)
}

pub fn products(a: &Args, w: W) -> Result<(), String> {
    let ncat = a.count("categories", 50)?.max(1);
    let (since, until) = range(a)?;
    let (mut s, c) =
        open(a, &["id", "sku", "title", "category", "price_cents", "currency", "stock", "created_at"], "products", 1000, w)?;
    let mut t = String::new();
    for id in c.start_id..c.start_id.saturating_add(c.count) {
        let mut r = Rng::keyed(c.seed, SALT_PRODUCT, id);
        let adj = ADJECTIVES[r.below(ADJECTIVES.len() as u64) as usize];
        let mat = MATERIALS[r.below(MATERIALS.len() as u64) as usize];
        let noun = NOUNS[r.below(NOUNS.len() as u64) as usize];
        let cat = r.below(ncat) as usize;
        let stock = if r.chance(0.05) { 0 } else { r.below(500) };
        let created = since + r.below((until - since) as u64) as i64;
        s.row_start();
        s.uint(id);
        t.clear();
        let _ = write!(t, "SKU-{id:08}");
        s.str(&t);
        t.clear();
        let _ = write!(t, "{adj} {mat} {noun}");
        s.str(&t);
        t.clear();
        if cat < CATEGORIES.len() {
            t.push_str(CATEGORIES[cat]);
        } else {
            let _ = write!(t, "{}-{}", CATEGORIES[cat % CATEGORIES.len()], cat / CATEGORIES.len());
        }
        s.str(&t);
        s.int(product_price(c.seed, id));
        s.str("USD");
        s.uint(stock);
        s.ts(created);
        s.row_end();
        if s.failed() {
            break;
        }
    }
    s.finish().map(|_| ())
}

pub fn orders(a: &Args, w: W) -> Result<(), String> {
    let users = a.count("users", 100_000)?.max(1);
    let d = skew(a, "user-skew", "zipf:1.1", users)?;
    let (since, until) = range(a)?;
    let (mut s, c) = open(a, &["id", "user_id", "status", "total_cents", "currency", "created_at"], "orders", 1000, w)?;
    let sc = Scramble::new(users, c.seed);
    const STATUS: [&str; 6] = ["pending", "paid", "shipped", "delivered", "cancelled", "refunded"];
    let st = cumulative(&[5, 15, 15, 55, 7, 3]);
    const CUR: [&str; 5] = ["USD", "EUR", "GBP", "JPY", "KRW"];
    let cu = cumulative(&[70, 15, 8, 4, 3]);
    for id in c.start_id..c.start_id.saturating_add(c.count) {
        let mut r = Rng::keyed(c.seed, SALT_ORDER, id);
        let uid = pick(&d, &sc, &mut r);
        let status = STATUS[r.weighted(&st)];
        let total = (r.lognormal(4500.0, 0.9) as i64).clamp(100, 50_000_000);
        let cur = CUR[r.weighted(&cu)];
        let created = since + r.below((until - since) as u64) as i64;
        s.row_start();
        s.uint(id);
        s.uint(uid);
        s.str(status);
        s.int(total);
        s.str(cur);
        s.ts(created);
        s.row_end();
        if s.failed() {
            break;
        }
    }
    s.finish().map(|_| ())
}

pub fn order_items(a: &Args, w: W) -> Result<(), String> {
    let orders_n = a.opt_count("orders")?;
    let products = a.count("products", 10_000)?.max(1);
    let spec = a.str("items-per-order").unwrap_or("mean:3");
    let mean: f64 = spec
        .strip_prefix("mean:")
        .and_then(|m| m.parse().ok())
        .filter(|m: &f64| *m >= 1.0)
        .ok_or("usage: --items-per-order must be mean:N with N >= 1")?;
    let d = skew(a, "product-skew", "zipf:1.1", products)?;
    let (mut s, c) = open(
        a,
        &["order_id", "line_no", "product_id", "quantity", "unit_price_cents"],
        "order_items",
        1000,
        w,
    )?;
    let n_orders = orders_n.unwrap_or(c.count);
    let sc = Scramble::new(products, c.seed);
    let qty = cumulative(&[70, 20, 6, 3, 1]);
    for oid in c.start_id..c.start_id.saturating_add(n_orders) {
        let mut r = Rng::keyed(c.seed, SALT_LINES, oid);
        let lines = (1 + r.poisson(mean - 1.0)).min(100);
        for line in 1..=lines {
            let pid = pick(&d, &sc, &mut r);
            let q = 1 + r.weighted(&qty) as u64;
            s.row_start();
            s.uint(oid);
            s.uint(line);
            s.uint(pid);
            s.uint(q);
            s.int(product_price(c.seed, pid));
            s.row_end();
        }
        if s.failed() {
            break;
        }
    }
    s.finish().map(|_| ())
}

/// `gen tree`: complete F-ary tree. Node 1 is the root (parent NULL); node i's parent is (i-2)/F + 1.
pub fn tree(a: &Args, w: W) -> Result<(), String> {
    let fanout = a.count("fanout", 3)?.max(1);
    let nodes = a.count("nodes", 0)?;
    let mut s_args_count = None;
    if nodes > 0 {
        s_args_count = Some(nodes);
    }
    let (mut s, c) = open(a, &["id", "parent_id", "name", "depth"], "tree", 1000, w)?;
    let count = s_args_count.unwrap_or(c.count);
    let mut t = String::new();
    let mut depth_start = 1u64; // first id at current depth
    let mut depth = 0u64;
    let mut width = 1u64;
    for id in c.start_id..c.start_id.saturating_add(count) {
        while id >= depth_start.saturating_add(width) {
            depth_start += width;
            width = width.saturating_mul(fanout);
            depth += 1;
        }
        s.row_start();
        s.uint(id);
        if id == 1 {
            s.null();
        } else {
            s.uint((id - 2) / fanout + 1);
        }
        t.clear();
        let _ = write!(t, "node_{id}");
        s.str(&t);
        s.uint(depth);
        s.row_end();
        if s.failed() {
            break;
        }
    }
    s.finish().map(|_| ())
}

#[cfg(test)]
mod tests {
    use crate::generate::testutil::run_gen;
    use std::collections::{HashMap, HashSet};

    #[test]
    fn deterministic() {
        for sub in ["users", "products", "orders", "order-items"] {
            let a = run_gen(&format!("{sub} --count 500 --seed 7"));
            assert_eq!(a, run_gen(&format!("{sub} --count 500 --seed 7")));
            assert_ne!(a, run_gen(&format!("{sub} --count 500 --seed 8")));
        }
    }

    #[test]
    fn users_shape_and_unique_emails() {
        let out = run_gen("users --count 20000");
        let mut lines = out.lines();
        assert_eq!(lines.next().unwrap(), "id,username,email,country,plan,created_at,last_login_at,is_active");
        let mut emails = HashSet::new();
        let mut plans: HashMap<String, u32> = HashMap::new();
        for l in lines {
            let f: Vec<&str> = l.split(',').collect();
            assert_eq!(f.len(), 8, "{l}");
            assert!(emails.insert(f[2].to_string()));
            assert!(f[5] <= f[6], "{l}");
            *plans.entry(f[4].to_string()).or_default() += 1;
        }
        assert_eq!(emails.len(), 20000);
        let free = plans["free"] as f64 / 20000.0;
        assert!((0.88..0.92).contains(&free), "{free}");
    }

    #[test]
    fn country_skew() {
        let out = run_gen("users --count 20000 --no-header");
        let us = out.lines().filter(|l| l.split(',').nth(3) == Some("US")).count();
        let uni = run_gen("users --count 20000 --no-header --country-skew uniform");
        let us_u = uni.lines().filter(|l| l.split(',').nth(3) == Some("US")).count();
        assert!(us > 5 * us_u, "{us} vs {us_u}");
    }

    #[test]
    fn heavy_buyers_and_start_id() {
        let out = run_gen("orders --count 50000 --users 1000 --no-header --user-skew zipf:1.2");
        let mut c: HashMap<&str, u32> = HashMap::new();
        for l in out.lines() {
            *c.entry(l.split(',').nth(1).unwrap()).or_default() += 1;
        }
        assert!(*c.values().max().unwrap() > 3000);
        // row N is independent of where generation starts
        let all = run_gen("users --count 10 --no-header");
        let tail = run_gen("users --count 5 --start-id 6 --no-header");
        assert_eq!(all.lines().skip(5).collect::<Vec<_>>().join("\n") + "\n", tail);
    }

    #[test]
    fn order_items_mean() {
        let out = run_gen("order-items --orders 5000 --products 100 --items-per-order mean:3 --no-header");
        let n = out.lines().count() as f64 / 5000.0;
        assert!((2.8..3.2).contains(&n), "{n}");
    }

    #[test]
    fn sql_shape() {
        let out = run_gen("products --count 2500 --format sql --table items");
        assert_eq!(out.matches("INSERT INTO items (id, sku,").count(), 3);
        assert!(out.ends_with(");\n"));
        assert!(run_gen("orders --count 2 --format ndjson").starts_with("{\"id\":1,\"user_id\":"));
    }

    #[test]
    fn tree_shape() {
        let out = run_gen("tree --nodes 14 --fanout 3 --no-header");
        let rows: Vec<Vec<&str>> = out.lines().map(|l| l.split(',').collect()).collect();
        assert_eq!(rows.len(), 14);
        assert_eq!(rows[0], ["1", "", "node_1", "0"]);
        assert_eq!(rows[1], ["2", "1", "node_2", "1"]);
        assert_eq!(rows[4], ["5", "2", "node_5", "2"]);
        assert_eq!(rows[13][3], "3");
    }
}
