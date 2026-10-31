//! A scripted browser: one cookie jar per instance, redirects followed by hand so every hop
//! can be inspected. The jar keys cookies by host:port and ignores `Secure`/`SameSite`
//! (stricter than a browser on scoping, looser on transport; everything is loopback HTTP).

use reqwest::cookie::CookieStore;
use reqwest::header::HeaderValue;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use url::Url;

#[derive(Default)]
pub struct Jar(Mutex<HashMap<String, HashMap<String, String>>>);

fn origin(u: &Url) -> String {
    format!("{}:{}", u.host_str().unwrap_or(""), u.port_or_known_default().unwrap_or(0))
}

impl CookieStore for Jar {
    fn set_cookies(&self, headers: &mut dyn Iterator<Item = &HeaderValue>, url: &Url) {
        let mut m = self.0.lock().expect("lock");
        let entry = m.entry(origin(url)).or_default();
        for h in headers {
            let Ok(s) = h.to_str() else { continue };
            let mut parts = s.split(';');
            let Some((k, v)) = parts.next().and_then(|kv| kv.trim().split_once('=')) else { continue };
            let expired = parts.any(|a| {
                let a = a.trim().to_ascii_lowercase();
                a == "max-age=0" || a.starts_with("expires=thu, 01 jan 1970") || a.starts_with("expires=thu, 01-jan-1970")
            });
            if expired || v.is_empty() {
                entry.remove(k);
            } else {
                entry.insert(k.to_string(), v.to_string());
            }
        }
    }
    fn cookies(&self, url: &Url) -> Option<HeaderValue> {
        let m = self.0.lock().expect("lock");
        let c = m.get(&origin(url))?;
        if c.is_empty() {
            return None;
        }
        let s = c.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; ");
        HeaderValue::from_str(&s).ok()
    }
}

#[derive(Debug, Clone)]
pub struct Page {
    pub url: Url,
    pub status: u16,
    pub location: Option<String>,
    pub body: String,
}

impl Page {
    pub fn next(&self) -> Option<Url> {
        let loc = self.location.as_ref()?;
        self.url.join(loc).ok()
    }
}

#[derive(Debug, Clone)]
pub struct Form {
    pub action: Url,
    pub fields: Vec<(String, String)>,
}

impl Form {
    pub fn get(&self, k: &str) -> Option<&str> {
        self.fields.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str())
    }
    pub fn set(&mut self, k: &str, v: &str) {
        if let Some(f) = self.fields.iter_mut().find(|(n, _)| n == k) {
            f.1 = v.to_string();
        } else {
            self.fields.push((k.to_string(), v.to_string()));
        }
    }
}

/// Parse the first form on a page (optionally the one with a given id or name).
pub fn form(page: &Page, id_or_name: Option<&str>) -> Option<Form> {
    let doc = scraper::Html::parse_document(&page.body);
    let sel = scraper::Selector::parse("form").expect("selector");
    let input = scraper::Selector::parse("input").expect("selector");
    let f = doc.select(&sel).find(|f| {
        id_or_name.is_none_or(|n| f.value().attr("id") == Some(n) || f.value().attr("name") == Some(n))
    })?;
    let action = page.url.join(f.value().attr("action").unwrap_or("")).ok()?;
    let fields = f
        .select(&input)
        .filter_map(|i| Some((i.value().attr("name")?.to_string(), i.value().attr("value").unwrap_or("").to_string())))
        .collect();
    Some(Form { action, fields })
}

#[derive(Clone)]
pub struct Browser {
    pub http: reqwest::Client,
    pub hops: Arc<Mutex<Vec<String>>>,
}

impl Browser {
    pub fn new() -> Self {
        let http = reqwest::Client::builder()
            .cookie_provider(Arc::new(Jar::default()))
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(15))
            .build()
            .expect("client");
        Self { http, hops: Arc::default() }
    }

    async fn page(&self, url: Url, resp: reqwest::Response) -> Result<Page, String> {
        let status = resp.status().as_u16();
        let location = resp.headers().get("location").and_then(|v| v.to_str().ok()).map(String::from);
        let body = resp.text().await.map_err(|e| e.to_string())?;
        self.hops.lock().expect("lock").push(format!("{status} {}", url.as_str().split('?').next().unwrap_or("")));
        Ok(Page { url, status, location, body })
    }

    pub async fn get(&self, url: &str) -> Result<Page, String> {
        let u = Url::parse(url).map_err(|e| e.to_string())?;
        let r = self.http.get(u.clone()).send().await.map_err(|e| e.to_string())?;
        self.page(u, r).await
    }

    pub async fn post(&self, f: &Form) -> Result<Page, String> {
        let r = self.http.post(f.action.clone()).form(&f.fields).send().await.map_err(|e| e.to_string())?;
        self.page(f.action.clone(), r).await
    }

    /// Follow 3xx redirects (GET) until a non-redirect page, or until `stop` says so.
    pub async fn follow(&self, mut p: Page, stop: impl Fn(&Url) -> bool) -> Result<Page, String> {
        for _ in 0..20 {
            if !(300..400).contains(&p.status) {
                return Ok(p);
            }
            let next = p.next().ok_or("redirect without location")?;
            if stop(&next) {
                return Ok(p);
            }
            p = self.get(next.as_str()).await?;
        }
        Err("too many redirects".into())
    }

    pub async fn get_follow(&self, url: &str) -> Result<Page, String> {
        let p = self.get(url).await?;
        self.follow(p, |_| false).await
    }
}
