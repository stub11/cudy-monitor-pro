//! Bounded, read-only monitor resources and confirmed resource health alerts.
//! No service/network mutations, log inference, directory walks or external probes.
use serde_json::{json, Value};

pub const STALE_SEC: u64 = 6;
pub const DISK_INTERVAL_SEC: u64 = 10;
const DISK_STALE_SEC: u64 = 25;
const HIGH: f64 = 90.0;
const RECOVER: f64 = 85.0;
const CONFIRM: u8 = 2;

pub fn self_ticks(source: &str) -> (Option<u64>, &'static str) {
    if source.is_empty() { return (None, "unavailable"); }
    let value = source.rsplit_once(')').and_then(|(_, tail)| {
        let fields: Vec<_> = tail.split_whitespace().take(13).collect();
        fields.get(11)?.parse::<u64>().ok()?.checked_add(fields.get(12)?.parse::<u64>().ok()?)
    });
    (value, if value.is_some() { "ok" } else { "invalid" })
}

#[derive(Clone, Debug)]
pub struct OwnResources {
    previous_ticks: Option<u64>,
    cpu: Option<f64>,
    cpu_quality: &'static str,
    rss: Option<f64>,
    rss_quality: &'static str,
    binary_bytes: Option<u64>,
    disk_quality: &'static str,
}
impl OwnResources {
    pub fn new(ticks: (Option<u64>, &'static str), rss: (Option<f64>, &'static str), disk: (Option<u64>, &'static str)) -> Self {
        Self { previous_ticks: ticks.0, cpu: None, cpu_quality: if ticks.1 == "ok" { "warming" } else {ticks.1},
            rss: rss.0, rss_quality: rss.1, binary_bytes: disk.0, disk_quality: disk.1 }
    }
    pub fn update(&mut self, ticks: (Option<u64>, &'static str), system_delta: Option<u64>, system_quality: &'static str,
        rss: (Option<f64>, &'static str), disk: (Option<u64>, &'static str)) {
        let delta = ticks.0.zip(self.previous_ticks).and_then(|(now, old)| now.checked_sub(old));
        let value = delta.zip(system_delta).filter(|(self_delta, total)| *total > 0 && self_delta <= total)
            .map(|(self_delta, total)| 100.0 * self_delta as f64 / total as f64);
        self.cpu_quality = if ticks.1 != "ok" { ticks.1 }
            else if system_quality != "ok" { system_quality }
            else if ticks.0.is_none() || self.previous_ticks.is_none() || system_delta == Some(0) { "warming" }
            else if value.is_none() { "invalid" } else { "ok" };
        self.cpu = value.filter(|_| self.cpu_quality == "ok");
        self.previous_ticks = ticks.0;
        self.rss = rss.0; self.rss_quality = rss.1;
        self.binary_bytes = disk.0; self.disk_quality = disk.1;
    }
    pub fn json(&self, age: u64) -> Value {
        let stale=age>STALE_SEC;
        let quality=|q|if stale {"stale"}else{q};
        json!({"cpu_pct": if stale {None} else {self.cpu}, "rss_mb": if stale {None} else {self.rss},
            "disk_bytes": if stale {None} else {self.binary_bytes}, "sample_age_sec":age,
            "quality":{"cpu":quality(self.cpu_quality),"rss":quality(self.rss_quality),"disk":quality(self.disk_quality)},
            "source":{"cpu":"/proc/self/stat / /proc/stat (total CPU capacity)","rss":"/proc/self/status VmRSS","disk":"/proc/self/exe (logical file length)"},
            "disk_scope":"running_executable_logical_bytes","package_bytes":null,"data_bytes":null,"logs_bytes":null})
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Slot {
    // Exactly one retained current/last incident per kind, bounded memory.
    episodes: u32,
    active: bool,
    valid: bool,
    since: u64,
    updated: u64,
    value: Option<f64>,
    high: u8,
    low: u8,
    pending_since: u64,
}
impl Slot {
    fn observe(&mut self, value: Option<f64>, now: u64) -> Option<&'static str> {
        let Some(value) = value.filter(|n| n.is_finite() && (0.0..=100.0).contains(n)) else {
            self.valid=false; self.high=0; self.low=0; self.value=None; return None;
        };
        self.valid=true;
        if self.active || self.episodes==0 {self.value=Some(value);self.updated=now;}
        if !self.active {
            self.low=0;
            if value >= HIGH {
                if self.high==0 {self.pending_since=now;}
                self.high=self.high.saturating_add(1);
                if self.high>=CONFIRM {
                    self.active=true; self.episodes=self.episodes.saturating_add(1);
                    self.since=self.pending_since;self.value=Some(value);self.updated=now; self.high=0; return Some("active");
                }
            } else {self.high=0;}
        } else {
            self.high=0;
            if value <= RECOVER {
                self.low=self.low.saturating_add(1);
                if self.low>=CONFIRM {self.active=false;self.low=0;return Some("recovered");}
            } else {self.low=0;}
        }
        None
    }
    fn item(&self, kind: &str, title: &str, source: &str, stale: bool) -> Option<Value> {
        if self.episodes==0 {return None;}
        let state=if self.active && (!self.valid||stale) {"unconfirmed"} else if self.active {"active"}else{"recovered"};
        let value=if stale||!self.valid{None}else{self.value};
        let detail=match state {
            "active"=>"Порог превышен в двух последовательных измерениях.",
            "recovered"=>"Два последовательных измерения подтвердили восстановление.",
            _=>"Свежий статус не подтверждён; восстановление не установлено."
        };
        Some(json!({"id":kind,"kind":kind,"severity":"warning","source":source,"title":title,"detail":detail,
            "state":state,"since_sec":self.since,"updated_sec":self.updated,"count":self.episodes,
            "evidence":{"value_pct":value,"trigger_pct":HIGH,"recovery_pct":RECOVER}}))
    }
}
#[derive(Clone, Debug, Default)]
pub struct Alerts {
    cpu: Slot, ram: Slot, storage: Slot,
    cpu_quality: &'static str, ram_quality: &'static str, storage_quality: &'static str,
    disk_sample_sec: Option<u64>,
    disk_source: &'static str,
}
impl Alerts {
    pub fn disk_due(&self, now:u64)->bool { self.disk_sample_sec.map_or(true,|old|now.saturating_sub(old)>=DISK_INTERVAL_SEC) }
    // Return only transitions (never a repeated event or an inferred failure).
    pub fn observe(&mut self, now:u64, cpu:(Option<f64>, &'static str), ram:(Option<f64>, &'static str), disk:Option<(Option<f64>, &'static str, &'static str)>)->[Option<&'static str>;3] {
        self.cpu_quality=cpu.1;self.ram_quality=ram.1;
        let a=self.cpu.observe(cpu.0.filter(|_|cpu.1=="ok"),now);
        let b=self.ram.observe(ram.0.filter(|_|ram.1=="ok"),now);
        let c=if let Some((value,quality,source))=disk {
            // Never evaluate the same disk observation twice.
            self.disk_sample_sec=Some(now);self.storage_quality=quality;self.disk_source=source;
            self.storage.observe(value.filter(|_|quality=="ok"),now)
        } else {None};
        [a,b,c]
    }
    pub fn json(&self, now:u64, age:u64)->Value {
        let stale=age>STALE_SEC;
        let disk_stale=self.disk_sample_sec.is_some_and(|at|now.saturating_sub(at)>DISK_STALE_SEC);
        let q=|quality:&str,old| if old {"stale".to_string()}else if quality.is_empty(){"warming".to_string()}else{quality.to_string()};
        let cpu=q(self.cpu_quality,stale);let ram=q(self.ram_quality,stale);let storage=q(self.storage_quality,stale||disk_stale);
        let available=[&cpu,&ram,&storage].iter().filter(|v|v.as_str()=="ok").count();
        let items=[self.cpu.item("high_cpu","Высокая нагрузка CPU","/proc/stat",stale),
            self.ram.item("high_ram","Высокое использование RAM","/proc/meminfo MemAvailable",stale),
            self.storage.item("high_storage","Мало места на накопителе",self.disk_source,stale||disk_stale)]
            .into_iter().flatten().collect::<Vec<_>>();
        json!({"availability":match available{0=>"unavailable",3=>"ok",_=>"partial"},"sample_age_sec":age,
            "checks":{"cpu":cpu,"ram":ram,"storage":storage,"dns":"unavailable","wan":"unavailable","logs":"unavailable"},"items":items})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn own_resources_zero_null_stale_reset() {
        let mut own=OwnResources::new((Some(10),"ok"),(Some(0.0),"ok"),(Some(0),"ok"));
        assert_eq!(own.json(0)["quality"]["cpu"],"warming");
        own.update((Some(10),"ok"),Some(100),"ok",(Some(0.0),"ok"),(Some(123),"ok"));
        assert_eq!(own.json(2)["cpu_pct"],0.0);assert_eq!(own.json(2)["rss_mb"],0.0);
        assert_eq!(own.json(2)["disk_bytes"],123);
        own.update((Some(15),"ok"),Some(100),"ok",(None,"unavailable"),(None,"unavailable"));
        assert_eq!(own.json(2)["cpu_pct"],5.0);assert!(own.json(2)["rss_mb"].is_null());
        assert_eq!(own.json(7)["quality"]["cpu"],"stale");assert!(own.json(7)["cpu_pct"].is_null());
        own.update((Some(1),"ok"),Some(100),"ok",(Some(1.0),"ok"),(Some(2),"ok"));
        assert_eq!(own.json(0)["quality"]["cpu"],"invalid");
        assert!(own.json(0)["package_bytes"].is_null());
        assert_eq!(self_ticks("broken"),(None,"invalid"));
        assert_eq!(self_ticks(""),(None,"unavailable"));
    }
    #[test] fn alerts_debounce_hysteresis_dedupe_and_unknown() {
        let mut alerts=Alerts::default();
        let ok=|v|(Some(v),"ok");let absent=(None,"unavailable");
        assert_eq!(alerts.observe(2,ok(91.0),ok(0.0),Some((Some(95.0),"ok","df /opt"))),[None,None,None]);
        assert!(alerts.json(2,0)["items"].as_array().unwrap().is_empty());
        assert!(!alerts.disk_due(10));assert!(alerts.disk_due(12));
        assert_eq!(alerts.observe(4,ok(92.0),ok(0.0),None)[0],Some("active"));
        let v=alerts.json(4,0);assert_eq!(v["items"][0]["state"],"active");assert_eq!(v["items"][0]["count"],1);
        assert_eq!(alerts.observe(6,ok(88.0),ok(0.0),None)[0],None);
        assert_eq!(alerts.observe(8,absent,ok(0.0),None)[0],None);
        assert_eq!(alerts.json(8,0)["items"][0]["state"],"unconfirmed");
        assert_eq!(alerts.observe(10,ok(80.0),ok(0.0),None)[0],None);
        assert_eq!(alerts.observe(12,ok(80.0),ok(0.0),Some((Some(96.0),"ok","df /opt"))),[Some("recovered"),None,Some("active")]);
        assert_eq!(alerts.json(12,0)["items"][0]["state"],"recovered");
        alerts.observe(13,ok(75.0),ok(0.0),None);
        assert_eq!(alerts.json(13,0)["items"][0]["updated_sec"],12);
        assert_eq!(alerts.json(40,0)["items"][1]["state"],"unconfirmed");
        for t in (14..10014).step_by(2) { alerts.observe(t,ok(95.0),ok(95.0),None); }
        let v=alerts.json(10014,0);assert_eq!(v["items"].as_array().unwrap().len(),3);assert_eq!(v["items"][0]["count"],2);
        assert_eq!(v["checks"]["dns"],"unavailable");assert_eq!(v["checks"]["wan"],"unavailable");
        assert_eq!(alerts.json(10021,7)["items"][0]["state"],"unconfirmed");
        assert!(std::mem::size_of::<Alerts>()<1024);assert!(std::mem::size_of::<OwnResources>()<256);
    }
}
