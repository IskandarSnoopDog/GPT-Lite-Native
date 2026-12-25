use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use jsonwebtoken::{decode, decode_header, DecodingKey, Validation, Algorithm};
use rand::{rngs::OsRng, RngCore};
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{fs, io::Write, path::PathBuf, time::{Duration, Instant, SystemTime, UNIX_EPOCH}};
use url::Url;

const ISSUER: &str = "https://auth.openai.com";
const AUTH: &str = "https://auth.openai.com/api/accounts/authorize";
const TOKEN: &str = "https://auth.openai.com/api/accounts/oauth/token";
const RESOURCE: &str = "https://api.openai.com/v1";
const SCOPE: &str = "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";
const PLAN: &str = "chatgpt.tokens.use.direct";

#[derive(Clone, Serialize, Deserialize, Default)]
pub struct Profile {
    pub client_id: String,
    pub email: String,
    pub subject: String,
    pub id_token: String,
    pub access_token: String,
    pub refresh_token: String,
    pub scope: String,
    pub expiry: u64,
}
impl Profile {
    pub fn enabled(&self) -> bool { !self.access_token.is_empty() && self.scope.split_whitespace().any(|s| s == PLAN) }
    pub fn label(&self, i: usize) -> String { format!("{} - Connection {}{}", if self.email.is_empty() { "ChatGPT" } else { &self.email }, i+1, if self.enabled() { "" } else { " (disconnected)" }) }
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Store { pub host_id: String, pub profiles: Vec<Profile>, pub active: Option<usize> }
impl Store {
    pub fn new() -> Self { Self { host_id: format!("urn:uuid:{}", uuid::Uuid::new_v4()), profiles: vec![], active: None } }
    pub fn selected(&self) -> Option<&Profile> { self.active.and_then(|i| self.profiles.get(i)) }
    pub fn save(&self) -> Result<(), String> {
        let dir = dir()?; fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let raw = serde_json::to_vec(self).map_err(|_| "Gagal serialisasi akun".to_owned())?;
        let protected = protect(&raw, true)?;
        let mut f = tempfile::NamedTempFile::new_in(&dir).map_err(|e| e.to_string())?;
        f.write_all(&protected).map_err(|e| e.to_string())?;
        f.as_file().sync_all().map_err(|e| e.to_string())?;
        f.persist(dir.join("accounts.dpapi")).map_err(|e| e.error.to_string())?;
        Ok(())
    }
    pub fn load() -> Result<Self, String> {
        let p = dir()?.join("accounts.dpapi");
        match fs::read(p) {
            Ok(bytes) => { let raw = protect(&bytes, false)?; serde_json::from_slice(&raw).map_err(|_| "Data akun rusak.".into()) },
            Err(e) if e.kind()==std::io::ErrorKind::NotFound => { let s=Self::new(); s.save()?; Ok(s) },
            Err(e) => Err(e.to_string()),
        }
    }
}
pub fn dir() -> Result<PathBuf, String> { std::env::var_os("LOCALAPPDATA").map(|x| PathBuf::from(x).join("GPTLiteNative")).ok_or("LOCALAPPDATA tidak tersedia.".into()) }

#[cfg(windows)]
fn protect(raw: &[u8], encrypt: bool) -> Result<Vec<u8>, String> {
    use windows_sys::Win32::{Foundation::LocalFree, Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN}};
    use std::ptr::{null, null_mut};
    let input = CRYPT_INTEGER_BLOB { cbData: u32::try_from(raw.len()).map_err(|_| "Data terlalu besar")?, pbData: raw.as_ptr() as *mut u8 };
    let mut output = CRYPT_INTEGER_BLOB { cbData: 0, pbData: null_mut() };
    unsafe {
        let result = if encrypt { CryptProtectData(&input, null(), null(), null(), null(), CRYPTPROTECT_UI_FORBIDDEN, &mut output) }
        else { CryptUnprotectData(&input, null_mut(), null(), null(), null(), CRYPTPROTECT_UI_FORBIDDEN, &mut output) };
        if result == 0 { return Err("Windows DPAPI gagal melindungi atau membuka data akun.".into()); }
        let bytes = if output.cbData == 0 { vec![] } else { std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec() };
        LocalFree(output.pbData as _);
        Ok(bytes)
    }
}
#[cfg(not(windows))]
fn protect(_: &[u8], _: bool) -> Result<Vec<u8>, String> { Err("Penyimpanan akun ini khusus Windows.".into()) }

pub fn http(timeout: u64) -> Result<Client, String> { Client::builder().connect_timeout(Duration::from_secs(15)).timeout(Duration::from_secs(timeout)).redirect(reqwest::redirect::Policy::none()).build().map_err(|_| "Gagal menyiapkan HTTPS.".into()) }
fn random() -> String { let mut b=[0u8;32]; OsRng.fill_bytes(&mut b); URL_SAFE_NO_PAD.encode(b) }
fn now() -> u64 { SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() }
fn field(v: &Value, name: &str) -> Result<String,String> { v[name].as_str().filter(|s| !s.is_empty()).map(str::to_owned).ok_or_else(|| format!("Respons OAuth tidak memiliki {name}.")) }
fn json_response(r: reqwest::blocking::Response, action: &str) -> Result<Value, String> {
    let status = r.status(); if !status.is_success() { return Err(format!("{action}: HTTP {status}. Periksa izin atau coba login kembali.")); }
    r.json().map_err(|_| format!("{action}: format respons tidak valid."))
}
fn exchange(form: &[(&str, &str)]) -> Result<Value, String> {
    let r = http(30)?.post(TOKEN).form(form).send().map_err(|_| "Koneksi token OAuth gagal.".to_owned())?;
    json_response(r, "Token OAuth")
}
fn verify(token: &str, client_id: &str, nonce: &str) -> Result<Value,String> {
    let h = decode_header(token).map_err(|_| "Header ID token tidak valid.")?;
    if h.alg != Algorithm::RS256 { return Err("Algoritma ID token tidak didukung.".into()); }
    let kid = h.kid.ok_or("ID token tidak memiliki key ID.")?;
    let keys = json_response(http(20)?.get("https://auth.openai.com/.well-known/jwks.json").send().map_err(|_| "Gagal mengambil kunci verifikasi OpenAI.")?, "JWKS")?;
    let key = keys["keys"].as_array().and_then(|a| a.iter().find(|k| k["kid"].as_str()==Some(kid.as_str()) && k["kty"]=="RSA")).ok_or("Kunci verifikasi tidak ditemukan.")?;
    let decoding = DecodingKey::from_rsa_components(key["n"].as_str().ok_or("JWKS n hilang")?, key["e"].as_str().ok_or("JWKS e hilang")?).map_err(|_| "Kunci verifikasi tidak valid.")?;
    let mut val = Validation::new(Algorithm::RS256); val.set_issuer(&[ISSUER]); val.set_audience(&[client_id]); val.set_required_spec_claims(&["exp", "iss", "aud", "sub"]); val.leeway=30;
    let claims=decode::<Value>(token,&decoding,&val).map_err(|_| "Verifikasi ID token gagal.")?.claims;
    if claims["nonce"].as_str()!=Some(nonce) { return Err("Nonce ID token tidak cocok.".into()); }
    if claims["aud"].as_array().is_some_and(|a| a.len()>1) && claims["azp"].as_str()!=Some(client_id) { return Err("Authorized party ID token tidak cocok.".into()); }
    if claims["azp"].as_str().is_some_and(|s|s!=client_id) { return Err("Authorized party ID token tidak cocok.".into()); }
    Ok(claims)
}

// Registration and returning login via OpenAI's documented public-client OAuth flow.
pub fn login(store: &mut Store, existing: Option<usize>) -> Result<(), String> {
    let old=existing.and_then(|i|store.profiles.get(i)).cloned();
    let server=tiny_http::Server::http("127.0.0.1:0").map_err(|_| "Tidak bisa membuka callback lokal.")?;
    let port=server.server_addr().to_ip().ok_or("Alamat callback tidak valid.")?.port();
    let redirect=format!("http://127.0.0.1:{port}/auth/callback");
    let state=random(); let nonce=random(); let verifier=random(); let challenge=URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let mut url=Url::parse(AUTH).map_err(|_| "Alamat otorisasi tidak valid.")?;
    {
        let mut q=url.query_pairs_mut();
        q.append_pair("client_id", old.as_ref().map(|p|p.client_id.as_str()).unwrap_or("dynamic_agent_client"))
            .append_pair("ext_agent_host_id", &store.host_id).append_pair("response_type","code")
            .append_pair("redirect_uri",&redirect).append_pair("scope",SCOPE).append_pair("resource",RESOURCE)
            .append_pair("state",&state).append_pair("nonce",&nonce).append_pair("code_challenge_method","S256").append_pair("code_challenge",&challenge);
        if let Some(p)=&old { if !p.email.is_empty() { q.append_pair("login_hint",&p.email); } if !p.id_token.is_empty() { q.append_pair("id_token_hint",&p.id_token); } }
        else { q.append_pair("agent_name_hint","GPT Lite Native"); }
    }
    open::that(url.as_str()).map_err(|_| "Tidak dapat membuka browser default.")?;
    let deadline=Instant::now()+Duration::from_secs(600);
    let (code, issued)=loop {
        if Instant::now()>=deadline { return Err("Waktu login habis. Coba lagi.".into()); }
        let Some(req)=server.recv_timeout(Duration::from_secs(1)).map_err(|_| "Callback lokal gagal.")? else { continue; };
        let parsed=Url::parse(&format!("http://127.0.0.1:{port}{}",req.url()));
        let Ok(parsed)=parsed else { let _=req.respond(tiny_http::Response::from_string("Bad request").with_status_code(400)); continue; };
        if req.method()!=&tiny_http::Method::Get || parsed.path()!="/auth/callback" { let _=req.respond(tiny_http::Response::from_string("Not found").with_status_code(404)); continue; }
        let q:std::collections::HashMap<String,String>=parsed.query_pairs().into_owned().collect();
        if q.get("state")!=Some(&state) { let _=req.respond(tiny_http::Response::from_string("Invalid state").with_status_code(400)); continue; }
        if q.contains_key("error") { let _=req.respond(tiny_http::Response::from_string("Authorization not granted. Return to GPT Lite Native.")); return Err("Otorisasi dibatalkan atau ditolak.".into()); }
        let id=q.get("client_id").cloned().or_else(||old.as_ref().map(|p|p.client_id.clone()));
        let (Some(code),Some(id))=(q.get("code").cloned(),id) else { let _=req.respond(tiny_http::Response::from_string("Incomplete authorization").with_status_code(400)); return Err("Callback OAuth tidak lengkap.".into()); };
        if code.is_empty() || id.is_empty() || id=="dynamic_agent_client" || old.as_ref().is_some_and(|p|p.client_id!=id) { let _=req.respond(tiny_http::Response::from_string("Invalid client").with_status_code(400)); return Err("Client ID OAuth tidak valid.".into()); }
        let _=req.respond(tiny_http::Response::from_string("Authorization received. Return to GPT Lite Native to finish sign-in."));
        break (code,id);
    };
    // Keep issued registration for retry if initial exchange fails.
    let index=if let Some(i)=existing { i } else {
        store.profiles.push(Profile{client_id:issued.clone(), ..Default::default()});
        store.save()?; store.profiles.len()-1
    };
    let token=exchange(&[("grant_type","authorization_code"),("client_id",&issued),("code",&code),("code_verifier",&verifier),("redirect_uri",&redirect),("resource",RESOURCE)])?;
    let id_token=field(&token,"id_token")?;
    let claims=verify(&id_token,&issued,&nonce)?;
    let subject=field(&claims,"sub")?;
    if old.as_ref().is_some_and(|p|!p.subject.is_empty() && p.subject!=subject) { return Err("Akun tidak sama dengan registrasi sebelumnya.".into()); }
    let profile=Profile{client_id:issued, email:claims["email"].as_str().unwrap_or("").into(), subject, id_token,
        access_token:field(&token,"access_token")?, refresh_token:token["refresh_token"].as_str().unwrap_or("").into(), scope:token["scope"].as_str().unwrap_or("").into(), expiry:now()+token["expires_in"].as_u64().unwrap_or(0)};
    store.profiles[index]=profile; store.active=Some(index); store.save()?; Ok(())
}

pub fn access(store: &mut Store) -> Result<String,String> {
    let i=store.active.ok_or("Login ChatGPT dahulu.")?;
    let p=store.profiles.get_mut(i).ok_or("Akun tidak ditemukan.")?;
    if !p.enabled() { return Err("Izin penggunaan paket ChatGPT belum diberikan. Login kembali dan izinkan penggunaan paket.".into()); }
    if p.expiry<=now()+90 {
        if p.refresh_token.is_empty() { return Err("Sesi berakhir. Login kembali.".into()); }
        let v=exchange(&[("grant_type","refresh_token"),("client_id",&p.client_id),("refresh_token",&p.refresh_token),("resource",RESOURCE)])?;
        let access=field(&v,"access_token")?;
        p.access_token=access;
        if let Some(t)=v["refresh_token"].as_str().filter(|s|!s.is_empty()) { p.refresh_token=t.into(); }
        if let Some(s)=v["scope"].as_str(){p.scope=s.into();}
        p.expiry=now()+v["expires_in"].as_u64().unwrap_or(0);
        // The original verified ID token is retained only as a login hint.
        store.save()?;
    }
    let p=store.profiles.get(i).ok_or("Akun tidak ditemukan.")?;
    if !p.enabled() { return Err("Izin paket ChatGPT tidak aktif.".into()); }
    Ok(p.access_token.clone())
}

pub fn logout(store: &mut Store) -> Result<(),String> {
    let i=store.active.ok_or("Tidak ada akun aktif.")?;
    let p=store.profiles.get_mut(i).ok_or("Akun tidak ditemukan.")?;
    let revoked=if p.refresh_token.is_empty() { true } else { (|| -> Result<bool,String> {
        let c=http(15)?; let config=json_response(c.get(format!("{ISSUER}/.well-known/openid-configuration")).send().map_err(|_| "Discovery gagal")?,"Discovery")?;
        let endpoint=Url::parse(&field(&config,"revocation_endpoint")?).map_err(|_| "Revocation URL tidak valid")?;
        if endpoint.scheme()!="https" || endpoint.host_str()!=Some("auth.openai.com") { return Err("Revocation URL tidak dipercaya".into()); }
        for attempt in 0..3 { if let Ok(r)=c.post(endpoint.clone()).form(&[("token",p.refresh_token.as_str()),("token_type_hint","refresh_token"),("client_id",p.client_id.as_str())]).send() { if r.status()==200 {return Ok(true)} if !r.status().is_server_error(){break;} } std::thread::sleep(Duration::from_secs(1<<attempt)); }
        Ok(false)
    })().unwrap_or(false) };
    p.access_token.clear(); p.refresh_token.clear(); p.id_token.clear(); p.scope.clear(); p.expiry=0;
    store.save()?;
    if revoked { Ok(()) } else { Err("Logout lokal berhasil; pencabutan sesi server belum dikonfirmasi. Putuskan akses di ChatGPT Settings.".into()) }
}

#[derive(Clone, Deserialize)]
pub struct Model { pub slug:String, pub display_name:String, pub visibility:String }
pub fn models(store: &mut Store) -> Result<Vec<Model>,String> {
    let access=access(store)?;
    let v=json_response(http(25)?.get(format!("{RESOURCE}/models")).bearer_auth(access).send().map_err(|_| "Gagal mengambil model.")?,"Model")?;
    let a:Vec<Model>=serde_json::from_value(v["models"].clone()).map_err(|_| "Format katalog model tidak didukung.")?;
    let result:Vec<_>=a.into_iter().filter(|m|m.visibility=="list").collect();
    if result.is_empty(){Err("Tidak ada model yang tersedia bagi akun ini.".into())}else{Ok(result)}
}
