# GPT Lite Native - GitHub build

Aplikasi lokal Windows 11 x64, menggunakan Rust + egui/eframe Glow, tanpa
Electron, Chromium, WebView2, .NET, atau API Key. Login memakai OAuth resmi
OpenAI; chat memakai Responses API dengan token dari login. Aplikasi ini
bukan produk resmi OpenAI. Kelayakan penggunaan paket ditentukan oleh OpenAI
serta kebijakan workspace. Riwayat ChatGPT dan Memory tidak tersinkronisasi.

## Build tanpa menginstal Rust di laptop

1. Buat repo baru di https://github.com/new (repo pribadi, pilih Private
   jika hanya untuk diri sendiri). Centang Add a README agar branch main ada.
2. Ekstrak ZIP proyek ini. Di repo, pilih Add file > Upload files. Seret isi
   folder proyek ini (bukan folder induk atau ZIP): Cargo.toml, PORTABLE.txt,
   README.md, src, .github, dan .gitignore. Commit ke branch main.
3. Pastikan folder src berisi main.rs dan auth.rs dan workflow berada tepat
   di .github/workflows/build-windows.yml. Jika folder .github tidak ikut
   terunggah, pilih Add file > Create new file. Ketik nama file lengkap
   .github/workflows/build-windows.yml, lalu salin isi file YAML lokal tadi.
4. Buka tab Actions > Build GPT Lite Portable. Jika diminta, aktifkan Actions.
   Workflow berjalan otomatis saat push file proyek; jika belum mulai,
   pilih Run workflow > main > Run workflow. Jangan jalankan dua kali jika
   sudah ada run aktif. Repo privat tunduk pada kuota Actions akun GitHub.
5. Buka run yang sukses (centang hijau), scroll ke Artifacts, klik
   GPT-Lite-Portable-Windows-x64. Ekstrak ZIP hasil tersebut dan jalankan
   GPT-Lite.exe. Jika build gagal, buka log langkah merah untuk diagnosis.

Workflow menggunakan runner Windows 2022 dan Rust stable, membangun target
x86_64-pc-windows-msvc dengan CRT statis, kemudian mengunggah executable,
README, checksum dan Cargo.lock hasil build. File Cargo.lock disertakan di
artifact agar versi dependensi bisa ditinjau dan dikunci untuk build berikut.
Tidak ada secrets, token login, atau API Key yang perlu diunggah ke GitHub.

## Status dan batasan

Source diadaptasi dari GPT Lite Native Login v2.0. Belum diuji kompilasi
Windows, login akun nyata, atau konsumsi RAM. Workflow memeriksa build dan
header PE x64, bukan keberhasilan login atau GUI. Tidak ada exe dalam ZIP
source ini. Tidak ada shortcut global/system tray. Sesi disimpan secara
lokal dan dilindungi DPAPI, sehingga portable berarti exe tidak memerlukan
installer, bukan token yang bisa dipindahkan ke komputer lain.

Dokumentasi: https://developers.openai.com/siwc/token-sharing-open-source/
