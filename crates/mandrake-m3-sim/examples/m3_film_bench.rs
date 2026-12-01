use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicUsize, Ordering};

use mandrake_m3_sim::{M3Sim, m3_dir};
use mandrake_tag::TagArchive;
use mandrake_tag::m3::open_m3_tags;

fn find_m3_dir() -> Option<PathBuf> {
    let d = m3_dir();
    d.join("tags/small.tag").is_file().then_some(d)
}

struct Fnv(u64);

impl Fnv {
    fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
    fn bytes(&mut self, b: &[u8]) {
        for &x in b {
            self.0 = (self.0 ^ u64::from(x)).wrapping_mul(0x0100_0000_01b3);
        }
    }
    fn u16(&mut self, v: u16) {
        self.bytes(&v.to_le_bytes());
    }
    fn u32(&mut self, v: u32) {
        self.bytes(&v.to_le_bytes());
    }
    fn i32(&mut self, v: i32) {
        self.bytes(&v.to_le_bytes());
    }
    fn i16(&mut self, v: i16) {
        self.bytes(&v.to_le_bytes());
    }
}

fn draws_hash(sim: &M3Sim) -> u64 {
    let mut h = Fnv::new();
    for d in &sim.rng.log {
        h.u32(d.site);
        h.u32(d.state);
    }
    h.0
}

fn state_hash(sim: &M3Sim) -> u64 {
    let mut h = Fnv::new();
    h.u32(sim.tick);
    h.u32(sim.rng.state());
    h.u32(sim.sync_tick);
    h.u32(sim.sync_seed);
    h.u32(sim.monsters.len() as u32);
    for m in &sim.monsters {
        h.i16(m.identifier);
        h.bytes(&m.monster_tag.0);
        h.u32(m.object_index as u32);
        h.i16(m.team);
        h.u32(m.flags);
        h.i16(m.idle_timer);
    }
    h.u32(sim.objects.len() as u32);
    for o in &sim.objects {
        h.i32(o.x);
        h.i32(o.y);
        h.i32(o.z);
        h.u32(o.flags);
        h.u16(o.facing);
        h.i16(o.scale);
        h.u16(o.skmd_part);
        h.u16(o.txst_perm);
    }
    h.0
}

fn one_line(s: &str) -> String {
    s.replace(['\t', '\n', '\r'], " ")
}

fn parse_u32_auto(s: &str) -> Result<u32, String> {
    let s = s.trim();
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        u32::from_str_radix(hex, 16).map_err(|e| format!("invalid hex u32 '{s}': {e}"))
    } else {
        s.parse::<u32>()
            .map_err(|e| format!("invalid u32 '{s}': {e}"))
    }
}

fn bench_one_film(archive: &TagArchive, path: &str) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    let mut sim = match M3Sim::new_recording_with_archive(archive, &bytes) {
        Ok(s) => s,
        Err(s) => {
            return Ok(format!(
                "row\t{path}\t-\t0\t-\t0\t-\t-\t{:#x}\t{}",
                s.site,
                one_line(&s.reason)
            ));
        }
    };
    let end = sim.data.film.header.end_tick;
    let mut stop = None;
    while stop.is_none() && sim.tick < end {
        stop = sim.step().err();
    }
    let (site, reason) = match &stop {
        Some(s) => (format!("{:#x}", s.site), one_line(&s.reason)),
        None => ("-".into(), format!("end at tick {}", sim.tick)),
    };
    Ok(format!(
        "row\t{path}\tnew\t{}\t{end}\t{}\t{:016x}\t{:016x}\t{site}\t{reason}",
        sim.tick,
        sim.rng.log.len(),
        draws_hash(&sim),
        state_hash(&sim),
    ))
}

fn run_bench(archive: &TagArchive, films: &[String]) -> ExitCode {
    let workers = std::thread::available_parallelism()
        .map(usize::from)
        .unwrap_or(1)
        .min(films.len())
        .max(1);

    let mut ordered: Vec<Option<Result<String, String>>> = (0..films.len()).map(|_| None).collect();

    if workers <= 1 {
        for (idx, path) in films.iter().enumerate() {
            ordered[idx] = Some(bench_one_film(archive, path));
        }
    } else {
        let mut work_order: Vec<(usize, u64)> = films
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let len = std::fs::metadata(p).map_or(0, |m| m.len());
                (i, len)
            })
            .collect();
        work_order.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

        let next_pos = AtomicUsize::new(0);
        let batches: Vec<Vec<(usize, Result<String, String>)>> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..workers)
                .map(|_| {
                    scope.spawn(|| {
                        let mut local = Vec::new();
                        loop {
                            let pos = next_pos.fetch_add(1, Ordering::Relaxed);
                            if pos >= work_order.len() {
                                break;
                            }
                            let idx = work_order[pos].0;
                            local.push((idx, bench_one_film(archive, &films[idx])));
                        }
                        local
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().expect("bench worker panicked"))
                .collect()
        });
        for batch in batches {
            for (idx, res) in batch {
                ordered[idx] = Some(res);
            }
        }
    }

    let mut failed = false;
    for slot in ordered {
        match slot.expect("missing film result") {
            Ok(line) => println!("{line}"),
            Err(err) => {
                eprintln!("{err}");
                failed = true;
            }
        }
    }
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

struct RngRow {
    sim_tick: u32,
    reference_tick: u32,
    rng_before: u32,
    rng_after: u32,
    draw_count: usize,
}

fn parse_rng_tsv(path: &Path) -> Result<Vec<RngRow>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut rows = Vec::new();
    for (line_no, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with("sim_tick") {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 5 {
            return Err(format!(
                "{}:{}: expected 5 columns, got {}",
                path.display(),
                line_no + 1,
                cols.len()
            ));
        }
        rows.push(RngRow {
            sim_tick: parse_u32_auto(cols[0])?,
            reference_tick: parse_u32_auto(cols[1])?,
            rng_before: parse_u32_auto(cols[2])?,
            rng_after: parse_u32_auto(cols[3])?,
            draw_count: cols[4]
                .trim()
                .parse::<usize>()
                .map_err(|e| format!("invalid draw_count '{}': {e}", cols[4]))?,
        });
    }
    Ok(rows)
}

fn run_first_diff(archive: &TagArchive, film_path: &str, rng_tsv_path: &str) -> ExitCode {
    let film_bytes = match std::fs::read(film_path) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("{film_path}: {e}");
            return ExitCode::FAILURE;
        }
    };
    let rows = match parse_rng_tsv(Path::new(rng_tsv_path)) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    let mut sim = match M3Sim::new_recording_with_archive(archive, &film_bytes) {
        Ok(s) => s,
        Err(s) => {
            println!(
                "stop\ttick=0\tsite={:#x}\treason={}",
                s.site,
                one_line(&s.reason)
            );
            return ExitCode::FAILURE;
        }
    };

    let mut checked = 0usize;
    let mut last_tick = 0u32;
    for row in &rows {
        while sim.tick < row.sim_tick {
            sim.rng.log.clear();
            if let Err(s) = sim.step() {
                println!(
                    "stop\ttick={}\tsite={:#x}\treason={}",
                    sim.tick,
                    s.site,
                    one_line(&s.reason)
                );
                return ExitCode::FAILURE;
            }
        }
        if sim.tick > row.sim_tick {
            continue;
        }
        let got_before = sim.rng.state();
        sim.rng.log.clear();
        if let Err(s) = sim.step() {
            println!(
                "stop\ttick={}\tsite={:#x}\treason={}",
                row.sim_tick,
                s.site,
                one_line(&s.reason)
            );
            return ExitCode::FAILURE;
        }
        let got_after = sim.rng.state();
        let got_draws = sim.rng.log.len();
        checked += 1;
        last_tick = row.sim_tick;

        if got_before != row.rng_before || got_after != row.rng_after || got_draws != row.draw_count
        {
            println!(
                "first_diff tick={} reference_tick={} reference=(0x{:08x}->0x{:08x}, {} draws) sim=(0x{:08x}->0x{:08x}, {} draws)",
                row.sim_tick,
                row.reference_tick,
                row.rng_before,
                row.rng_after,
                row.draw_count,
                got_before,
                got_after,
                got_draws,
            );
            if std::env::var_os("M3_DUMP_DRAWS").is_some() {
                for (i, d) in sim.rng.log.iter().enumerate() {
                    println!(
                        "  draw[{i:3}] site=0x{:04x} state=0x{:08x}",
                        d.site, d.state
                    );
                }
            }
            return ExitCode::SUCCESS;
        }
    }

    println!("exact_match end_tick={last_tick} rows={checked}");
    ExitCode::SUCCESS
}

#[derive(Default)]
struct ReferenceRngMeta {
    reference_tick: Option<u32>,
    rng_before: Option<u32>,
    rng_after: Option<u32>,
    draw_count: Option<usize>,
}

struct ReferenceMonster {
    mi: usize,
    id: i16,
    team: i16,
    action: u8,
    flags: u32,
    flags2: u32,
    x: i32,
    y: i32,
    z: i32,
    facing: u16,
    target_mi: i32,
    blocked_ticks: i16,
    ma_idx: i32,
}

struct ReferenceMapAction {
    ma_idx: usize,
    next_tick: i32,
    flags: u32,
}

#[derive(Default)]
struct ReferenceTickSnapshot {
    rng: ReferenceRngMeta,
    monsters: Vec<ReferenceMonster>,
    map_actions: Vec<ReferenceMapAction>,
}

fn parse_state_tsv(path: &Path) -> Result<BTreeMap<u32, ReferenceTickSnapshot>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut snapshots: BTreeMap<u32, ReferenceTickSnapshot> = BTreeMap::new();
    for (line_no, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix('#') {
            let rest = rest.trim();
            if rest.starts_with("sim_tick=") {
                let mut tick = None;
                let mut meta = ReferenceRngMeta::default();
                for tok in rest.split_whitespace() {
                    if let Some((k, v)) = tok.split_once('=') {
                        match k {
                            "sim_tick" => tick = Some(parse_u32_auto(v)?),
                            "rng_before" => meta.rng_before = Some(parse_u32_auto(v)?),
                            "rng_after" => meta.rng_after = Some(parse_u32_auto(v)?),
                            "draw_count" => {
                                meta.draw_count = Some(
                                    v.parse::<usize>()
                                        .map_err(|e| format!("invalid draw_count '{v}': {e}"))?,
                                )
                            }
                            other if other.ends_with("_tick") => {
                                meta.reference_tick = Some(parse_u32_auto(v)?);
                            }
                            _ => {}
                        }
                    }
                }
                if let Some(t) = tick {
                    snapshots.entry(t).or_default().rng = meta;
                }
            }
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        match cols[0] {
            "M" => {
                if cols.len() < 15 {
                    return Err(format!(
                        "{}:{}: M row needs 15 columns, got {}",
                        path.display(),
                        line_no + 1,
                        cols.len()
                    ));
                }
                let tick = parse_u32_auto(cols[1])?;
                let row = ReferenceMonster {
                    mi: cols[2]
                        .parse::<usize>()
                        .map_err(|e| format!("invalid mi '{}': {e}", cols[2]))?,
                    id: cols[3]
                        .parse::<i16>()
                        .map_err(|e| format!("invalid id '{}': {e}", cols[3]))?,
                    team: cols[4]
                        .parse::<i16>()
                        .map_err(|e| format!("invalid team '{}': {e}", cols[4]))?,
                    action: cols[5]
                        .parse::<u8>()
                        .map_err(|e| format!("invalid action '{}': {e}", cols[5]))?,
                    flags: parse_u32_auto(cols[6])?,
                    flags2: parse_u32_auto(cols[7])?,
                    x: cols[8]
                        .parse::<i32>()
                        .map_err(|e| format!("invalid x '{}': {e}", cols[8]))?,
                    y: cols[9]
                        .parse::<i32>()
                        .map_err(|e| format!("invalid y '{}': {e}", cols[9]))?,
                    z: cols[10]
                        .parse::<i32>()
                        .map_err(|e| format!("invalid z '{}': {e}", cols[10]))?,
                    facing: cols[11]
                        .parse::<u16>()
                        .map_err(|e| format!("invalid facing '{}': {e}", cols[11]))?,
                    target_mi: cols[12]
                        .parse::<i32>()
                        .map_err(|e| format!("invalid target_mi '{}': {e}", cols[12]))?,
                    blocked_ticks: cols[13]
                        .parse::<i16>()
                        .map_err(|e| format!("invalid blocked_ticks '{}': {e}", cols[13]))?,
                    ma_idx: cols[14]
                        .parse::<i32>()
                        .map_err(|e| format!("invalid ma_idx '{}': {e}", cols[14]))?,
                };
                snapshots.entry(tick).or_default().monsters.push(row);
            }
            "MA" => {
                if cols.len() < 5 {
                    return Err(format!(
                        "{}:{}: MA row needs 5 columns, got {}",
                        path.display(),
                        line_no + 1,
                        cols.len()
                    ));
                }
                let tick = parse_u32_auto(cols[1])?;
                let row = ReferenceMapAction {
                    ma_idx: cols[2]
                        .parse::<usize>()
                        .map_err(|e| format!("invalid ma_idx '{}': {e}", cols[2]))?,
                    next_tick: cols[3]
                        .parse::<i32>()
                        .map_err(|e| format!("invalid next_tick '{}': {e}", cols[3]))?,
                    flags: parse_u32_auto(cols[4])?,
                };
                snapshots.entry(tick).or_default().map_actions.push(row);
            }
            other => {
                return Err(format!(
                    "{}:{}: unknown row type '{other}'",
                    path.display(),
                    line_no + 1
                ));
            }
        }
    }
    Ok(snapshots)
}

fn diff_monster(sim: &M3Sim, rm: &ReferenceMonster) -> Option<String> {
    let Some(m) = sim.monsters.get(rm.mi) else {
        return Some(format!("M[{}] id={}: missing in sim", rm.mi, rm.id));
    };
    if !m.alive {
        return Some(format!(
            "M[{}] id={}: dead in sim (alive=false)",
            rm.mi, rm.id
        ));
    }
    let Some(o) = sim.objects.get(m.object_index) else {
        return Some(format!(
            "M[{}] id={}: missing object {}",
            rm.mi, rm.id, m.object_index
        ));
    };
    let mut diffs = Vec::new();
    if m.identifier != rm.id {
        diffs.push(format!("id={}=>{}", rm.id, m.identifier));
    }
    if m.team != rm.team {
        diffs.push(format!("team={}=>{}", rm.team, m.team));
    }
    if m.action != rm.action {
        diffs.push(format!("action={}=>{}", rm.action, m.action));
    }
    if m.flags != rm.flags {
        diffs.push(format!("flags=0x{:08x}=>0x{:08x}", rm.flags, m.flags));
    }
    if m.flags2 != rm.flags2 {
        diffs.push(format!("flags2=0x{:08x}=>0x{:08x}", rm.flags2, m.flags2));
    }
    if o.x != rm.x {
        diffs.push(format!("x={}=>{}", rm.x, o.x));
    }
    if o.y != rm.y {
        diffs.push(format!("y={}=>{}", rm.y, o.y));
    }
    if o.z != rm.z {
        diffs.push(format!("z={}=>{}", rm.z, o.z));
    }
    if o.facing != rm.facing {
        diffs.push(format!("facing={}=>{}", rm.facing, o.facing));
    }
    let sim_target = m.target.map_or(-1i32, |t| t as i32);
    if sim_target != rm.target_mi {
        diffs.push(format!("target_mi={}=>{}", rm.target_mi, sim_target));
    }
    if m.blocked_ticks != rm.blocked_ticks {
        diffs.push(format!(
            "blocked_ticks={}=>{}",
            rm.blocked_ticks, m.blocked_ticks
        ));
    }
    let sim_ma = m.map_action_index.map_or(-1i32, |i| i as i32);
    if sim_ma != rm.ma_idx {
        diffs.push(format!("ma_idx={}=>{}", rm.ma_idx, sim_ma));
    }
    if diffs.is_empty() {
        None
    } else {
        Some(format!("M[{}] id={}: {}", rm.mi, rm.id, diffs.join(" ")))
    }
}

fn diff_map_action(sim: &M3Sim, rma: &ReferenceMapAction) -> Option<String> {
    let Some(a) = sim.map_actions.actions.get(rma.ma_idx) else {
        return Some(format!("MA[{}]: missing in sim", rma.ma_idx));
    };
    let mut diffs = Vec::new();
    if a.record.time != rma.next_tick {
        diffs.push(format!("next_tick={}=>{}", rma.next_tick, a.record.time));
    }
    if a.record.flags != rma.flags {
        diffs.push(format!(
            "flags=0x{:08x}=>0x{:08x}",
            rma.flags, a.record.flags
        ));
    }
    if diffs.is_empty() {
        None
    } else {
        Some(format!(
            "MA[{}] ({}): {}",
            rma.ma_idx,
            a.record.tag,
            diffs.join(" ")
        ))
    }
}

fn run_diff_state(archive: &TagArchive, film_path: &str, state_tsv_path: &str) -> ExitCode {
    const MAX_PER_SECTION: usize = 20;

    let film_bytes = match std::fs::read(film_path) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("{film_path}: {e}");
            return ExitCode::FAILURE;
        }
    };
    let snapshots = match parse_state_tsv(Path::new(state_tsv_path)) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    let mut sim = match M3Sim::new_recording_with_archive(archive, &film_bytes) {
        Ok(s) => s,
        Err(s) => {
            println!(
                "stop\ttick=0\tsite={:#x}\treason={}",
                s.site,
                one_line(&s.reason)
            );
            return ExitCode::FAILURE;
        }
    };

    for (&tick, snap) in &snapshots {
        while sim.tick < tick {
            sim.rng.log.clear();
            if let Err(s) = sim.step() {
                println!(
                    "stop\ttick={}\tsite={:#x}\treason={}",
                    sim.tick,
                    s.site,
                    one_line(&s.reason)
                );
                return ExitCode::FAILURE;
            }
        }
        let got_before = sim.rng.state();
        sim.rng.log.clear();
        if let Err(s) = sim.step() {
            println!(
                "stop\ttick={tick}\tsite={:#x}\treason={}",
                s.site,
                one_line(&s.reason)
            );
            return ExitCode::FAILURE;
        }
        let got_after = sim.rng.state();
        let got_draws = sim.rng.log.len();

        let rng_status = match (snap.rng.rng_before, snap.rng.rng_after, snap.rng.draw_count) {
            (Some(eb), Some(ea), Some(ed)) => {
                if eb == got_before && ea == got_after && ed == got_draws {
                    format!("rng=MATCH(0x{got_before:08x}->0x{got_after:08x}, {got_draws} draws)")
                } else {
                    format!(
                        "rng=DIFF(reference=0x{eb:08x}->0x{ea:08x}/{ed} sim=0x{got_before:08x}->0x{got_after:08x}/{got_draws})"
                    )
                }
            }
            _ => format!("rng=0x{got_before:08x}->0x{got_after:08x}/{got_draws}"),
        };

        let mut monster_diffs = Vec::new();
        let mut seen_mi = HashSet::with_capacity(snap.monsters.len());
        for om in &snap.monsters {
            seen_mi.insert(om.mi);
            if let Some(d) = diff_monster(&sim, om) {
                monster_diffs.push(d);
            }
        }
        for (mi, m) in sim.monsters.iter().enumerate() {
            if m.alive && !seen_mi.contains(&mi) {
                monster_diffs.push(format!(
                    "M[{mi}] id={}: extra live monster in sim (team={} action={})",
                    m.identifier, m.team, m.action
                ));
            }
        }

        let mut ma_diffs = Vec::new();
        let mut seen_ma = HashSet::with_capacity(snap.map_actions.len());
        for oma in &snap.map_actions {
            seen_ma.insert(oma.ma_idx);
            if let Some(d) = diff_map_action(&sim, oma) {
                ma_diffs.push(d);
            }
        }
        for (ma_idx, a) in sim.map_actions.actions.iter().enumerate() {
            if a.record.identifier != 0
                && (a.record.flags & 0x10) != 0
                && !seen_ma.contains(&ma_idx)
            {
                ma_diffs.push(format!(
                    "MA[{ma_idx}]: extra active in sim (next_tick={} flags=0x{:08x})",
                    a.record.time, a.record.flags
                ));
            }
        }

        let reference_tick_str = snap
            .rng
            .reference_tick
            .map_or_else(String::new, |o| format!(" reference_tick={o}"));
        println!(
            "tick={tick}{reference_tick_str} {rng_status} monster_diffs={} ma_diffs={}",
            monster_diffs.len(),
            ma_diffs.len()
        );
        for d in monster_diffs.iter().take(MAX_PER_SECTION) {
            println!("  {d}");
        }
        if monster_diffs.len() > MAX_PER_SECTION {
            println!(
                "  ... (+{} more monster diffs)",
                monster_diffs.len() - MAX_PER_SECTION
            );
        }
        for d in ma_diffs.iter().take(MAX_PER_SECTION) {
            println!("  {d}");
        }
        if ma_diffs.len() > MAX_PER_SECTION {
            println!(
                "  ... (+{} more MA diffs)",
                ma_diffs.len() - MAX_PER_SECTION
            );
        }
    }

    ExitCode::SUCCESS
}

fn usage() {
    eprintln!("usage:");
    eprintln!("  m3_film_bench <film> [<film>...]");
    eprintln!("  m3_film_bench --first-diff <film> <rng_tsv>");
    eprintln!("  m3_film_bench --diff-state <film> <state_tsv>");
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        usage();
        return ExitCode::from(2);
    }
    let Some(dir) = find_m3_dir() else {
        println!(
            "skip: no Myth III data (M3_DATA_DIR, or {} without tags/small.tag)",
            m3_dir().display()
        );
        return ExitCode::SUCCESS;
    };
    let archive = match open_m3_tags(&dir) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("open Myth III archives in {}: {e}", dir.display());
            return ExitCode::FAILURE;
        }
    };

    match args[0].as_str() {
        "--first-diff" => {
            if args.len() != 3 {
                usage();
                return ExitCode::from(2);
            }
            run_first_diff(&archive, &args[1], &args[2])
        }
        "--diff-state" => {
            if args.len() != 3 {
                usage();
                return ExitCode::from(2);
            }
            run_diff_state(&archive, &args[1], &args[2])
        }
        _ => run_bench(&archive, &args),
    }
}
