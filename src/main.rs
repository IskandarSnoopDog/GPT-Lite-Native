#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
mod auth;
use auth::{Store, Model};
use eframe::egui;
use serde_json::{json, Value};
use std::{fs::{File, OpenOptions}, io::{BufRead, BufReader}, sync::mpsc::{self, Receiver, Sender, TryRecvError}, thread};

#[derive(Clone)]
struct Message { role: &'static str, text: String }
enum Event { Delta(String), ChatFinished(Store, Result<(), String>), AccountFinished(Store, Result<Vec<Model>, String>) }
enum AccountAction { Add, Reconnect(usize), Select(usize), Refresh, Logout }
struct Lite {
    _lock: Option<File>, storage_error: bool, store: Store, models: Vec<Model>, model: String,
    prompt: String, messages: Vec<Message>, rx: Option<Receiver<Event>>, error: String,
    pin: bool, dark: bool, settings: bool, focus: bool, status: String,
}
impl Lite {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        cc.egui_ctx.set_visuals(egui::Visuals::dark());
        let loaded=(|| -> Result<(File, Store),String> {
            let dir=auth::dir()?; std::fs::create_dir_all(&dir).map_err(|e|e.to_string())?;
            let f=OpenOptions::new().create(true).read(true).write(true).open(dir.join("instance.lock")).map_err(|e|e.to_string())?;
            fs2::FileExt::try_lock_exclusive(&f).map_err(|_| "GPT Lite sudah berjalan. Tutup instance lain dahulu.".to_owned())?;
            let store=Store::load()?; Ok((f,store))
        })();
        let (lock, store, error)=match loaded { Ok((f,s))=>(Some(f),s,String::new()), Err(e)=>(None,Store::new(),e) };
        let storage_error=lock.is_none();
        let mut app=Self{_lock:lock,storage_error,store,models:vec![],model:String::new(),prompt:String::new(),messages:vec![],rx:None,error,pin:false,dark:true,settings:false,focus:true,status:String::new()};
        if !storage_error && app.store.selected().is_some_and(|p|p.enabled()) { app.account(&cc.egui_ctx,AccountAction::Refresh); }
        app
    }
    fn account(&mut self, ctx: &egui::Context, action: AccountAction) {
        if self.rx.is_some() || self.storage_error {return;}
        self.error.clear();
        self.status=match &action {AccountAction::Add|AccountAction::Reconnect(_)=>"Selesaikan login di browser default",AccountAction::Logout=>"Signing out...",_=>"Memeriksa akun dan model..."}.into();
        let (tx,rx)=mpsc::channel(); self.rx=Some(rx);
        let mut s=self.store.clone(); let ctx=ctx.clone();
        thread::spawn(move || {
            let result=(|| -> Result<Vec<Model>,String> {
                match action {
                    AccountAction::Add=>auth::login(&mut s,None)?,
                    AccountAction::Reconnect(i)=>auth::login(&mut s,Some(i))?,
                    AccountAction::Select(i)=>{if i>=s.profiles.len(){return Err("Akun tidak tersedia".into());} s.active=Some(i); s.save()?;},
                    AccountAction::Refresh=>{},
                    AccountAction::Logout=>{auth::logout(&mut s)?;return Ok(vec![])},
                }
                auth::models(&mut s)
            })();
            let _=tx.send(Event::AccountFinished(s,result));ctx.request_repaint();
        });
    }
    fn start(&mut self, ctx: &egui::Context) {
        if self.rx.is_some() || self.storage_error || self.prompt.trim().is_empty() || self.model.is_empty() {return;}
        self.error.clear(); self.status="Menjawab...".into();
        self.messages.push(Message{role:"user",text:self.prompt.trim().to_owned()});self.prompt.clear();
        let from=self.messages.len().saturating_sub(40);
        let input:Vec<Value>=self.messages[from..].iter().filter(|m|!m.text.is_empty()).map(|m|json!({"role":m.role,"content":m.text})).collect();
        self.messages.push(Message{role:"assistant",text:String::new()});
        let (tx,rx)=mpsc::channel();self.rx=Some(rx);
        let mut s=self.store.clone();let model=self.model.clone();let ctx=ctx.clone();
        thread::spawn(move || {
            let result=auth::access(&mut s).and_then(|token|stream(&token,&model,input,&tx,&ctx));
            let _=tx.send(Event::ChatFinished(s,result));ctx.request_repaint();
        });
    }
    fn poll(&mut self) {
        let mut finished=false;
        if let Some(rx)=&self.rx {loop {match rx.try_recv() {
            Ok(Event::Delta(delta))=>{if let Some(m)=self.messages.last_mut(){m.text.push_str(&delta);}},
            Ok(Event::ChatFinished(s,result))=>{
                self.store=s;
                if let Err(e)=result {self.error=e;}
                if self.messages.last().is_some_and(|m|m.role=="assistant" && m.text.is_empty()) {
                    self.messages.pop();if let Some(m)=self.messages.pop(){self.prompt=m.text;}
                    if self.error.is_empty(){self.error="Tidak ada jawaban teks.".into();}
                }
                self.focus=true;finished=true;break;
            },
            Ok(Event::AccountFinished(s,result))=>{
                if self.store.active!=s.active {self.messages.clear();self.prompt.clear();}
                self.store=s; self.models.clear();
                match result {Ok(m)=>self.models=m,Err(e)=>self.error=e}
                if !self.models.iter().any(|m|m.slug==self.model){self.model=self.models.first().map(|m|m.slug.clone()).unwrap_or_default();}
                self.focus=true;finished=true;break;
            },
            Err(TryRecvError::Empty)=>break,
            Err(TryRecvError::Disconnected)=>{self.error="Proses terputus. Buka ulang aplikasi untuk memuat sesi tersimpan.".into();finished=true;break;}
        }}}
        if finished {self.rx=None;self.status.clear();}
    }
}
fn stream(token:&str,model:&str,input:Vec<Value>,tx:&Sender<Event>,ctx:&egui::Context)->Result<(),String>{
    let r=auth::http(300)?.post("https://api.openai.com/v1/responses").bearer_auth(token).header("Accept","text/event-stream")
        .json(&json!({"model":model,"input":input,"stream":true,"store":false})).send().map_err(|_|"Koneksi ChatGPT gagal.".to_owned())?;
    let status=r.status();if !status.is_success(){return Err(format!("HTTP {status}. Periksa izin akun, model, atau kuota di Manage usage. Jika 401, login kembali."));}
    let mut data=String::new();
    for line in BufReader::new(r).lines(){
        let line=line.map_err(|_|"Stream terputus.".to_owned())?;
        if line.is_empty(){
            if data.is_empty(){continue;}
            if data=="[DONE]"{break;}
            let v:Value=serde_json::from_str(&data).map_err(|_|"Format stream tidak valid.".to_owned())?;data.clear();
            match v["type"].as_str().unwrap_or(""){
                "response.output_text.delta"|"response.refusal.delta"=>{if let Some(d)=v["delta"].as_str(){if tx.send(Event::Delta(d.into())).is_err(){return Err("Jendela ditutup.".into());}ctx.request_repaint();}},
                "response.completed"=>return Ok(()),
                "response.failed"|"response.incomplete"|"error"=>{
                    let code=v["response"]["error"]["code"].as_str().or_else(||v["code"].as_str()).unwrap_or("unknown_error");
                    let safe:String=code.chars().filter(|c|c.is_ascii_alphanumeric()||*c=='_').take(120).collect();
                    return Err(format!("Respons tidak selesai ({safe}). Periksa kuota, izin akun atau coba model lain."));
                },_=>{}
            }
        }else if let Some(part)=line.strip_prefix("data:"){if !data.is_empty(){data.push('\n');}data.push_str(part.strip_prefix(' ').unwrap_or(part));}
    }
    Err("Stream berakhir sebelum response.completed.".into())
}
impl eframe::App for Lite {
    fn update(&mut self,ctx:&egui::Context,_frame:&mut eframe::Frame){
        self.poll();let busy=self.rx.is_some();let allowed=!busy&&!self.storage_error;
        let mut action=None;
        egui::TopBottomPanel::top("toolbar").show(ctx,|ui|{
            ui.add_space(5.0);ui.horizontal_wrapped(|ui|{
                ui.heading("GPT Lite Native");ui.separator();
                if ui.add_enabled(!busy,egui::Button::new("+ Chat")).clicked(){self.messages.clear();self.prompt.clear();if !self.storage_error{self.error.clear();}self.focus=true;}
                if ui.button(if self.pin{"Pin: ON"}else{"Pin: OFF"}).clicked(){self.pin=!self.pin;ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(if self.pin{egui::WindowLevel::AlwaysOnTop}else{egui::WindowLevel::Normal}));}
                if ui.button(if self.dark{"Light"}else{"Dark"}).clicked(){self.dark=!self.dark;ctx.set_visuals(if self.dark{egui::Visuals::dark()}else{egui::Visuals::light()});}
                if ui.button("Account").clicked(){self.settings=!self.settings;}
            });
            ui.horizontal_wrapped(|ui|{
                if self.store.selected().is_some_and(|p|p.enabled()){
                    ui.small("Using ChatGPT plan");ui.hyperlink_to("Manage usage","https://chatgpt.com/settings/usage");
                }else{ui.small("Not connected to a ChatGPT plan");}
                if busy{ui.spinner();ui.small(&self.status);}
            });
            if !self.models.is_empty(){ui.add_enabled_ui(!busy,|ui|{
                let label=self.models.iter().find(|m|m.slug==self.model).map(|m|m.display_name.as_str()).unwrap_or("Choose model");
                egui::ComboBox::from_id_salt("model").selected_text(label).show_ui(ui,|ui|{
                    for m in &self.models{ui.selectable_value(&mut self.model,m.slug.clone(),&m.display_name);}
                });
            });}
            ui.add_space(4.0);
        });
        if self.settings{
            let mut opened=self.settings;
            egui::Window::new("ChatGPT account").open(&mut opened).collapsible(false).show(ctx,|ui|{
                ui.label("Login melalui browser resmi OpenAI. Tidak membutuhkan API Key.");
                for(i,p)in self.store.profiles.iter().enumerate(){ui.horizontal_wrapped(|ui|{
                    ui.label(p.label(i));
                    if self.store.active!=Some(i)&&ui.add_enabled(allowed,egui::Button::new("Select")).clicked(){action=Some(AccountAction::Select(i));}
                    if self.store.active==Some(i){ui.small("Active");}
                    if ui.add_enabled(allowed,egui::Button::new("Reconnect")).clicked(){action=Some(AccountAction::Reconnect(i));}
                });}
                if ui.add_enabled(allowed,egui::Button::new("Continue with ChatGPT")).clicked(){action=Some(AccountAction::Add);}
                if ui.add_enabled(allowed&&self.store.selected().is_some_and(|p|p.enabled()),egui::Button::new("Refresh models")).clicked(){action=Some(AccountAction::Refresh);}
                if ui.add_enabled(allowed&&self.store.selected().is_some(),egui::Button::new("Sign out")).clicked(){action=Some(AccountAction::Logout);}
                ui.hyperlink_to("Manage usage / disconnect in ChatGPT","https://chatgpt.com/settings/usage");
                ui.small("Token dilindungi Windows DPAPI. Chat hanya tersimpan di RAM aplikasi ini.");
            });self.settings=opened;
        }
        let can_send=allowed&&!self.model.is_empty()&&self.store.selected().is_some_and(|p|p.enabled());
        let mut send=false;
        egui::TopBottomPanel::bottom("composer").show(ctx,|ui|{
            ui.add_space(6.0);if !self.error.is_empty(){ui.colored_label(egui::Color32::from_rgb(222,105,105),&self.error);}
            let edit=ui.add_enabled(can_send,egui::TextEdit::multiline(&mut self.prompt).hint_text("Tanyakan apa saja...").desired_rows(3).desired_width(f32::INFINITY));
            if self.focus&&!self.settings&&can_send{edit.request_focus();self.focus=false;}
            if can_send&&(edit.has_focus()||edit.lost_focus())&&ui.input(|i|i.modifiers.ctrl&&i.key_pressed(egui::Key::Enter)){send=true;}
            ui.horizontal(|ui|{if ui.add_enabled(can_send&&!self.prompt.trim().is_empty(),egui::Button::new("Send")).clicked(){send=true;}ui.small("Ctrl+Enter untuk kirim");});ui.add_space(5.0);
        });
        egui::CentralPanel::default().show(ctx,|ui|{
            egui::ScrollArea::vertical().stick_to_bottom(true).auto_shrink([false,false]).show(ui,|ui|{
                if self.messages.is_empty(){ui.add_space(35.0);ui.vertical_centered(|ui|{
                    ui.heading("Apa yang bisa saya bantu?");ui.label("Chat cepat, native, tanpa browser engine.");
                    if self.models.is_empty(){
                        if self.store.selected().is_some_and(|p|p.enabled()){if ui.add_enabled(allowed,egui::Button::new("Refresh models")).clicked(){action=Some(AccountAction::Refresh);}}
                        else if ui.add_enabled(allowed,egui::Button::new("Continue with ChatGPT")).clicked(){if let Some(i)=self.store.active{action=Some(AccountAction::Reconnect(i));}else{action=Some(AccountAction::Add);}}
                    }
                });}
                for(i,m)in self.messages.iter().enumerate(){ui.push_id(i,|ui|{
                    ui.add_space(7.0);ui.horizontal(|ui|{ui.strong(if m.role=="user"{"Kamu"}else{"GPT"});if !m.text.is_empty()&&ui.small_button("Copy").clicked(){ctx.copy_text(m.text.clone());}});
                    if m.text.is_empty()&&busy{ui.spinner();}else{ui.add(egui::Label::new(&m.text).wrap().selectable(true));}ui.add_space(7.0);ui.separator();
                });}
            });
        });
        if let Some(a)=action{self.account(ctx,a);}else if send{self.start(ctx);}
    }
}
fn main()->eframe::Result<()>{
    let options=eframe::NativeOptions{viewport:egui::ViewportBuilder::default().with_inner_size([480.0,690.0]).with_min_inner_size([340.0,400.0]),renderer:eframe::Renderer::Glow,..Default::default()};
    eframe::run_native("GPT Lite Native",options,Box::new(|cc|Ok(Box::new(Lite::new(cc)))))
}
