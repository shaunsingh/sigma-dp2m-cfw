//! M6M verification suites (`m6m`, `custom`, `labels`) running the built image on `arm9::Cpu`.

pub mod custom;
pub mod labels;
pub mod m6m;

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use crate::image::{BASE, Image, Package, Sym, load_syms};
use crate::machine::Machine;

#[derive(Clone, Debug)]
pub struct LookEntry {
    pub cmcm: [i32; 9],
    pub knots: [u8; 18],
    pub flags: u32,
    pub aux: u8,
}

#[derive(Clone, Debug)]
pub struct FilmEntry {
    pub cm: u32,
    pub packed: u32,
    pub paper_cls: u32,
    pub auto_paper: u32,
    pub off_paper: u32,
    pub mono: u32,
}

/// Parsed tables from `out/m6m/catalog.c` — ground truth the built image must match.
#[derive(Clone, Debug)]
pub struct Generated {
    pub strings: Vec<String>,
    pub films: Vec<FilmEntry>,
    pub looks: Vec<LookEntry>,
    pub lv_mcas: Vec<[i8; 72]>,
    pub bw_tints: Vec<[i8; 2]>,
    pub tv_min: Vec<i32>,
    pub menus: BTreeMap<String, Vec<Vec<String>>>,
}

fn parse_i64(tok: &str) -> Result<i64, String> {
    let s = tok.trim().trim_end_matches('u');
    if let Some(neg) = s.strip_prefix('-') {
        return parse_i64(neg).map(|v| -v);
    }
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        i64::from_str_radix(hex, 16).map_err(|_| format!("bad hex '{tok}'"))
    } else {
        s.parse::<i64>().map_err(|_| format!("bad int '{tok}'"))
    }
}

fn extract_ints(line: &str) -> Vec<i64> {
    let code = line.split("/*").next().unwrap_or(line);
    let mut out = Vec::new();
    let bytes = code.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let neg = bytes[i] == b'-' && i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit();
        if neg || bytes[i].is_ascii_digit() {
            let start = i;
            if neg {
                i += 1;
            }
            if i + 1 < bytes.len() && bytes[i] == b'0' && (bytes[i + 1] == b'x' || bytes[i + 1] == b'X') {
                i += 2;
                while i < bytes.len() && bytes[i].is_ascii_hexdigit() {
                    i += 1;
                }
            } else {
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
            }
            if let Ok(v) = parse_i64(&code[start..i]) {
                out.push(v);
            }
        } else {
            i += 1;
        }
    }
    out
}

fn extract_block<'a>(text: &'a str, marker: &str) -> Result<Vec<&'a str>, String> {
    let start = text.find(marker).ok_or_else(|| format!("missing '{marker}' in catalog.c"))?;
    let brace = text[start..].find("{\n").ok_or_else(|| format!("missing '{{\\n' after '{marker}'"))? + start + 2;
    let end = text[brace..].find("\n};").ok_or_else(|| format!("missing '\\n}};' for '{marker}'"))? + brace;
    Ok(text[brace..end].lines().collect())
}

/// decode a packed `mp_*` byte stream back to 8-field menu rows (mirrors `menus_unpack` in ui.c)
fn unpack_menu(bytes: &[u8], fns: &[String]) -> Result<Vec<Vec<String>>, String> {
    if bytes.len() < 6 {
        return Err(format!("packed menu truncated ({} B)", bytes.len()));
    }
    let n = usize::from(bytes[0]);
    let desc = u32::from_be_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]);
    let shm = bytes[5];
    let mut pos = 6usize;
    let mut rd = |f: usize, code: u32| -> Result<String, String> {
        let len = if code == 5 { 1 } else { code as usize };
        if pos + len > bytes.len() {
            return Err(format!("packed menu truncated at offset {pos}"));
        }
        let val = bytes[pos..pos + len].iter().fold(0u32, |acc, &b| (acc << 8) | u32::from(b));
        pos += len;
        if code == 5 {
            return fns.get(val as usize).cloned().ok_or_else(|| format!("bad menu fn index {val}"));
        }
        let v = val << (((shm >> f) & 1) * 16);
        Ok(if f == 4 { v.to_string() } else { format!("{v:#X}") })
    };
    let mut cst = [const { String::new() }; 8];
    for (f, slot) in cst.iter_mut().enumerate() {
        let d = (desc >> (28 - 4 * f)) & 15;
        if d & 8 == 0 {
            *slot = rd(f, d)?;
        }
    }
    let mut rows = Vec::with_capacity(n);
    for _ in 0..n {
        let mut row = Vec::with_capacity(8);
        for (f, c) in cst.iter().enumerate() {
            let d = (desc >> (28 - 4 * f)) & 15;
            row.push(if d & 8 != 0 { rd(f, d & 7)? } else { c.clone() });
        }
        rows.push(row);
    }
    if pos != bytes.len() {
        return Err(format!("packed menu trailing bytes ({pos} != {})", bytes.len()));
    }
    Ok(rows)
}

impl Generated {
    pub fn parse(text: &str) -> Result<Self, String> {
        let pool_start = text
            .find("dp2m_string_pool[] =")
            .ok_or_else(|| "missing 'dp2m_string_pool[] =' in catalog.c".to_owned())?;
        let pool_body = text[pool_start..]
            .find('\n')
            .ok_or_else(|| "missing newline after dp2m_string_pool".to_owned())?
            + pool_start
            + 1;
        let pool_end = text[pool_body..]
            .find("\n;")
            .ok_or_else(|| "missing '\\n;' for dp2m_string_pool".to_owned())?
            + pool_body;
        let mut pool = Vec::new();
        for line in text[pool_body..pool_end].lines() {
            let t = line.trim();
            if let Some(rest) = t.strip_prefix('"')
                && let Some(end) = rest.rfind("\\0\"")
            {
                let mut chars = rest[..end].chars();
                while let Some(c) = chars.next() {
                    let ch = if c == '\\' { chars.next().unwrap_or(c) } else { c };
                    let mut b = [0u8; 4];
                    pool.extend_from_slice(ch.encode_utf8(&mut b).as_bytes());
                }
                pool.push(0);
            }
        }
        let mut strings = Vec::new();
        for line in extract_block(text, "dp2m_string_off[")? {
            for off in extract_ints(line) {
                let tail = usize::try_from(off)
                    .ok()
                    .and_then(|o| pool.get(o..))
                    .ok_or_else(|| format!("dp2m_string_pool has no string at {off}"))?;
                let n = tail
                    .iter()
                    .position(|&b| b == 0)
                    .ok_or_else(|| format!("dp2m_string_pool string at {off} is not terminated"))?;
                let s = String::from_utf8(tail[..n].to_vec())
                    .map_err(|e| format!("dp2m_string_pool not UTF-8 at {off}: {e}"))?;
                strings.push(s);
            }
        }

        let mut films = Vec::new();
        for (idx, line) in extract_block(text, "dp2m_films[")?.into_iter().enumerate() {
            let v = extract_ints(line);
            if v.len() >= 4 {
                films.push(FilmEntry {
                    cm: 9 + idx as u32,
                    packed: v[0] as u32,
                    paper_cls: v[1] as u32,
                    auto_paper: (v[2] as u32) & 7,
                    off_paper: (v[2] as u32) >> 4,
                    mono: v[3] as u32,
                });
            }
        }

        let mut looks = Vec::new();
        for line in extract_block(text, "dp2m_lv_looks[")? {
            let v = extract_ints(line);
            if v.len() >= 29 {
                let mut cmcm = [0i32; 9];
                for k in 0..9 {
                    cmcm[k] = v[k] as i32;
                }
                let mut knots = [0u8; 18];
                for k in 0..18 {
                    knots[k] = v[9 + k] as u8;
                }
                looks.push(LookEntry { cmcm, knots, flags: v[27] as u32, aux: v[28] as u8 });
            }
        }

        let mut bw_tints = Vec::new();
        for line in extract_block(text, "dp2m_bw_tint[")? {
            let v = extract_ints(line);
            if v.len() >= 2 {
                bw_tints.push([v[0] as i8, v[1] as i8]);
            }
        }

        let mut lv_mcas = Vec::new();
        for line in extract_block(text, "dp2m_lv_mcas[")? {
            let v = extract_ints(line);
            if v.len() >= 72 {
                let mut q = [0i8; 72];
                for k in 0..72 {
                    q[k] = v[k] as i8;
                }
                lv_mcas.push(q);
            }
        }

        let tv_pos = text.find("dp2m_tv_min_q16[7] = {").ok_or("missing dp2m_tv_min_q16")?;
        let tv_brace = text[tv_pos..].find('{').ok_or("missing '{' in dp2m_tv_min_q16")? + tv_pos + 1;
        let tv_end = text[tv_brace..].find('}').ok_or("missing '}' in dp2m_tv_min_q16")? + tv_brace;
        let tv_min: Vec<i32> = extract_ints(&text[tv_brace..tv_end]).into_iter().map(|v| v as i32).collect();

        let menu_fns: Vec<String> = extract_block(text, "dp2m_menu_fn[")?
            .into_iter()
            .filter_map(|l| l.trim().trim_end_matches(',').strip_prefix("(const void *)"))
            .map(str::to_owned)
            .collect();
        let mut menus = BTreeMap::new();
        let mut cursor = 0;
        let pat = "static const uint8_t mp_";
        while let Some(pos) = text[cursor..].find(pat) {
            let start = cursor + pos + pat.len();
            let Some(brack) = text[start..].find("[]") else { break };
            let name = format!("m_{}", text[start..start + brack].trim());
            let brace = text[start..].find("{\n").ok_or("missing mp_ brace")? + start + 2;
            let end = text[brace..].find("\n};").ok_or("missing mp_ end")? + brace;
            let bytes: Vec<u8> = text[brace..end]
                .lines()
                .flat_map(extract_ints)
                .map(|v| v as u8)
                .collect();
            menus.insert(name, unpack_menu(&bytes, &menu_fns)?);
            cursor = end + 3;
        }

        Ok(Self { strings, films, looks, lv_mcas, bw_tints, tv_min, menus })
    }
}

pub struct Build {
    pub dir: PathBuf,
    pub stock: Image,
    pub img: Image,
    pub pkg: Package,
    pub pkg_name: String,
    pub syms: BTreeMap<String, Sym>,
    pub cat: HashMap<String, u32>,
    pub catalog: Generated,
}

impl Build {
    pub fn load(out: &Path, fw: &Path) -> Result<Self, String> {
        let mut pkgs = Vec::new();
        for entry in fs::read_dir(out).map_err(|e| format!("read_dir {}: {e}", out.display()))? {
            let p = entry.map_err(|e| e.to_string())?.path();
            if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("bin"))
                && p.file_name()
                    .and_then(|s| s.to_str())
                    .is_some_and(|s| s.starts_with("DP1MV") || s.starts_with("DP2MV") || s.starts_with("DP3MV"))
            {
                pkgs.push(p);
            }
        }
        pkgs.sort();
        if pkgs.len() != 1 {
            return Err(format!("{}: expected one DPxMVxxx.bin, found {}", out.display(), pkgs.len()));
        }
        let pkg_path = &pkgs[0];
        let pkg_name = pkg_path.file_name().expect("package file name").to_string_lossy().into_owned();
        let pkg = Package::from_bytes(fs::read(pkg_path).map_err(|e| format!("read {}: {e}", pkg_path.display()))?)?;
        let stock = Image::load(fw)?;
        let img = Image::load(&out.join(pkg.model.m6m_filename()))?;
        if stock.model != img.model {
            return Err(format!(
                "stock firmware {} ({}) does not match built image {} (pass --fw for the matching model)",
                fw.display(),
                stock.model.name(),
                img.model.name(),
            ));
        }
        let syms = load_syms(&out.join("m6m/m6m.syms"))?;

        let cat_txt = fs::read_to_string(out.join("m6m/catalog.h")).map_err(|e| format!("read catalog.h: {e}"))?;
        let mut cat = HashMap::new();
        for line in cat_txt.lines() {
            let mut it = line.split_whitespace();
            if it.next() == Some("#define")
                && let (Some(k), Some(v)) = (it.next(), it.next())
                && let Ok(n) = parse_i64(v.strip_prefix("DP2M_U(").and_then(|s| s.strip_suffix(')')).unwrap_or(v))
            {
                cat.insert(k.to_owned(), n as u32);
            }
        }

        let gen_txt = fs::read_to_string(out.join("m6m/catalog.c")).map_err(|e| format!("read catalog.c: {e}"))?;
        let catalog = Generated::parse(&gen_txt)?;

        Ok(Self { dir: out.to_path_buf(), stock, img, pkg, pkg_name, syms, cat, catalog })
    }

    pub fn sym(&self, name: &str) -> u32 {
        self.syms.get(name).unwrap_or_else(|| panic!("missing symbol {name}")).va()
    }

    /// Machine w/ the menu tables already unpacked into RAM, as after `nv_load_copy` at boot
    pub fn mach(&self, lang: u32) -> Machine {
        let mut m = Machine::new(&self.img, lang);
        if let Some(s) = self.syms.get("menus_unpack") {
            m.call(s.va(), &[]).expect("menus_unpack");
        }
        m
    }

    pub fn sym_info(&self, name: &str) -> Sym {
        *self.syms.get(name).unwrap_or_else(|| panic!("missing symbol {name}"))
    }

    pub fn has_eos(&self) -> bool {
        self.catalog.menus.get("m_13a").is_some_and(|rows| rows.len() >= 3)
    }

    pub fn cat(&self, name: &str) -> u32 {
        *self.cat.get(name).unwrap_or_else(|| panic!("missing catalog.h define {name}"))
    }

    pub fn value(&self, field: &str) -> u32 {
        let f = field
            .strip_prefix("G(")
            .or_else(|| field.strip_prefix("S("))
            .and_then(|s| s.strip_suffix(')'))
            .unwrap_or(field);
        if let Some(s) = self.syms.get(f) {
            s.addr
        } else {
            parse_i64(f).unwrap_or_else(|e| panic!("catalog field '{field}': {e}")) as u32
        }
    }
}

pub struct Report {
    pub passed: usize,
    pub failed: usize,
    pub fails: Vec<String>,
    pub verbose: bool,
}

impl Report {
    pub fn new(verbose: bool) -> Self {
        Self { passed: 0, failed: 0, fails: Vec::new(), verbose }
    }

    pub fn check(&mut self, ok: bool, what: impl Into<String>) -> bool {
        let what = what.into();
        if self.verbose {
            println!("  {} {what}", if ok { "PASS" } else { "FAIL" });
        }
        if ok {
            self.passed += 1;
        } else {
            self.failed += 1;
            self.fails.push(what);
        }
        ok
    }

    #[expect(clippy::needless_pass_by_value, reason = "test assertion helper takes owned or Copy values directly")]
    pub fn eq<T: PartialEq + std::fmt::Debug>(&mut self, got: T, exp: T, what: impl Into<String>) -> bool {
        let what = what.into();
        if got == exp {
            self.check(true, what)
        } else {
            self.check(false, format!("{what}: got {got:?}, expected {exp:?}"))
        }
    }
}

/// 32-byte menu row helper shared across verify suites and RE.
#[derive(Clone, Copy, Debug)]
pub struct MenuRow {
    pub va: u32,
    pub w: [u32; 8],
}

impl MenuRow {
    pub fn id(self) -> u32 { self.w[0] }
    pub fn qs_icon(self) -> u32 { self.w[1] & 0xFFFF }
    pub fn strip_icon(self) -> u32 { self.w[2] & 0xFFFF }
    pub fn osd_icon(self) -> u32 { self.w[2] >> 16 }
    pub fn sid(self) -> u32 { self.w[3] >> 16 }
    pub fn value(self) -> u32 { self.w[4] }
    pub fn get(self) -> u32 { self.w[5] }
    pub fn set(self) -> u32 { self.w[6] }
    pub fn extra(self) -> u32 { self.w[7] }
}

pub fn read_rows_img(img: &Image, va: u32, limit: usize) -> Vec<MenuRow> {
    let mut out = Vec::new();
    for k in 0..limit {
        let a = va + (32 * k) as u32;
        let w = core::array::from_fn(|i| img.u32(a + (4 * i) as u32));
        if w.iter().all(|&x| x == 0) {
            break;
        }
        out.push(MenuRow { va: a, w });
    }
    out
}

pub fn read_rows_mach(m: &Machine, va: u32, limit: usize) -> Vec<MenuRow> {
    let mut out = Vec::new();
    for k in 0..limit {
        let a = va + (32 * k) as u32;
        let w = core::array::from_fn(|i| m.u32(a + (4 * i) as u32));
        if w.iter().all(|&x| x == 0) {
            break;
        }
        out.push(MenuRow { va: a, w });
    }
    out
}

pub fn menu_tables(m: &mut Machine, ids: impl IntoIterator<Item = u32>) -> BTreeMap<u32, u32> {
    let mut out = BTreeMap::new();
    for mid in ids {
        // dp2m tables live in RAM (.bss, decoded by menus_unpack), stock ones in the image
        if let Ok(t) = m.menu_table(mid)
            && (BASE..crate::machine::RAM_END - 32).contains(&t)
            && m.rd(t, 32).iter().any(|&b| b != 0)
        {
            out.insert(mid, t);
        }
    }
    out
}

pub struct SuiteResult {
    pub name: &'static str,
    pub pass: usize,
    pub fail: usize,
    pub details: Vec<String>,
}

pub fn run_suites(build: &Build, only: &[&str], verbose: bool) -> Vec<SuiteResult> {
    let all = ["m6m", "custom", "labels"];
    let selected: Vec<&str> = if only.is_empty() { all.to_vec() } else { only.to_vec() };
    let run_one = |name: &str| -> SuiteResult {
        if verbose {
            println!("== {name}");
        }
        let mut r = Report::new(verbose);
        let res = match name {
            "m6m" => m6m::run(build, &mut r),
            "custom" => custom::run(build, &mut r),
            "labels" => labels::run(build, &mut r),
            _ => Err(format!("unknown suite '{name}'")),
        };
        if let Err(e) = res {
            r.check(false, format!("suite aborted: {e}"));
        }
        let static_name = match name {
            "m6m" => "m6m",
            "custom" => "custom",
            "labels" => "labels",
            _ => "unknown",
        };
        SuiteResult { name: static_name, pass: r.passed, fail: r.failed, details: r.fails }
    };
    if !verbose && selected.len() > 1 {
        return std::thread::scope(|s| {
            let handles: Vec<_> = selected.iter().map(|&n| s.spawn(move || run_one(n))).collect();
            handles.into_iter().map(|h| h.join().expect("verify suite worker")).collect()
        });
    }
    selected.into_iter().map(run_one).collect()
}
