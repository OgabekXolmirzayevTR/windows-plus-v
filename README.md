# windows-plus-v

Windows uchun Win+V clipboard tarixi, to'liq Rust'da yozilgan. Windows'ning o'z
Win+V paneli o'rniga ochiladi va admin huquqisiz, faqat joriy foydalanuvchi
uchun ishlaydi.

## Imkoniyatlar

- **Win+V** bosilganda Windows paneli emas, shu ilova ochiladi (kursor/caret yonida).
- Har bir nusxa (Ctrl+C) **SQLite** bazaga yoziladi: matn (HTML va RTF versiyalari bilan), rasm (PNG), fayllar ro'yxati.
  Boshqa formatlar (audio, ilovalarning ichki formatlari) saqlanmaydi.
  Bir xil narsa qayta nusxalansa, element bitta qoladi, lekin har bir nusxa `copy_events` jadvalida alohida saqlanadi.
- Element ustiga bosish yoki **Enter** — tanlangan narsa clipboard'ga qo'yiladi va oldingi oynaga avtomatik joylashtiriladi (Ctrl+V).
- Qidiruv butun tarix bo'yicha ishlaydi.
- Pin qilish va o'chirish (masalan, nusxalangan parolni).
- **Hamma** nusxa saqlanadi, parol menejerlari "tarixga qo'shmang" deb belgilaganlari ham. Keraksizini qo'lda yoki *Tozalash* sahifasidan o'chiring.
- **Tozalash** (savatcha tugmasi): butun tarixni yoki dan–gacha (sana + vaqt) oralig'idagi nusxalarni o'chirish. Tasdiqlash so'raladi; o'chirilgandan keyin baza fayli ham siqiladi (VACUUM), ya'ni ma'lumot diskda qolmaydi.
- Tray ikonka: Ochish, Sozlamalar, Chiqish.

### Sozlamalar: oynada nima ko'rinadi

| Variant | Nima ko'rinadi |
|---|---|
| **Windows kabi** (standart) | oxirgi 50 ta element + pin qilinganlar |
| Oxirgi 1 / 2 / 3 / 5 / 10 kun | shu muddatda nusxalanganlar + pin qilinganlar |
| Oraliq: dan … gacha | ikki sana/vaqt orasida nusxalanganlar + pin qilinganlar |

Bu sozlama faqat **ko'rinishni** belgilaydi. Bazadan hech narsa avtomatik o'chirilmaydi.

### Ishga tushish (Startup apps)

Birinchi ishga tushirilganda ilova o'zini **Startup apps** ro'yxatiga qo'shadi
(`HKCU\...\CurrentVersion\Run`, admin kerak emas), shuning uchun kompyuter
yoqilishi bilan ishlay boshlaydi. U *Sozlamalar > Ilovalar > Ishga tushirish* va
Task Manager'dagi "Startup apps" ro'yxatida ko'rinadi. O'chirish kerak bo'lsa,
ilova sozlamalaridagi belgini olib tashlang yoki o'sha ro'yxatlardan o'chiring;
ilova keyin uni o'zi qayta yoqmaydi. `cargo run` (debug build) startup ro'yxatiga o'zini avtomatik yozmaydi.

### Maxfiylik: hamma narsa lokal

- Barcha ma'lumotlar faqat shu kompyuterda, `%LOCALAPPDATA%\WinPlusV` papkasida turadi.
- Ilovada **hech qanday tarmoq kodi yo'q**: HTTP, telemetriya, yangilanish tekshiruvi yo'q.
- Buni tekshirish mumkin: CI har safar bog'liqliklar ichida HTTP/TLS/socket kutubxonalari yo'qligini
  va `src/` da tarmoq chaqiruvlari yo'qligini tekshiradi, topilsa build xato bilan tugaydi.

## Ma'lumotlar qayerda

`%LOCALAPPDATA%\WinPlusV\history.db` — repodan tashqarida. `.gitignore` barcha
`*.db`, `*.sqlite*` fayllarni chiqarib tashlaydi va CI ham bazani repoga tushib
qolmasligini tekshiradi (repo public).

Xatolar logi: `%LOCALAPPDATA%\WinPlusV\app.log` (clipboard tarkibi yozilmaydi).

## Yig'ish va ishga tushirish

Rust (stable, MSVC yoki GNU toolchain) kerak:

```powershell
cargo run            # debug, konsol bilan
cargo build --release
.\target\release\winplusv.exe
```

Rust o'rnatmasdan: GitHub Actions'dagi oxirgi CI run'dan `winplusv-windows-x64` artefaktini yuklab oling.

Testlar (istalgan OS'da, faqat baza qismi): `cargo test`.

## Qanday ishlaydi

- `src/win/hook.rs` — `WH_KEYBOARD_LL` hook. Win bosilgan holda V kelsa, uni "yutib" qo'yadi va o'z oynamizni ochadi. Start menyu ochilib ketmasligi uchun "mask" tugma (0xE8) yuboriladi.
- `src/win/clipboard.rs` — `AddClipboardFormatListener` orqali har bir o'zgarishni o'qiydi; qayta qo'yishda o'z yozuvimizni tarixga qo'shmaydi.
- `src/store.rs` — SQLite sxemasi va so'rovlar (`rusqlite`, bundled).
- `src/range.rs` — ko'rinish oralig'i (Windows kabi / N kun / dan–gacha).
- `ui/app.slint` — Slint UI.

## Ma'lum cheklovlar

- Admin huquqi bilan ishlayotgan oyna faol bo'lsa, oddiy jarayondagi hook Win+V ni ko'rmaydi (Windows UIPI cheklovi).
- Ish kompyuterida ishlatishdan oldin IT bo'limi bilan kelishib oling: clipboard tarixi maxfiy ma'lumotlarni saqlashi mumkin.
