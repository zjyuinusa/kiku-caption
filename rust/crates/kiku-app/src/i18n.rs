//! Tray and a few shell strings. The pages themselves live in `ui/src/i18n.ts` and use the same keys.

pub fn tray(lang: &str, key: &str) -> String {
    let table: &[(&str, [&str; 15])] = &[
        ("Tray.Show", ["打开主窗口", "Open main window", "メインウィンドウを開く", "메인 창 열기", "Abrir la ventana principal", "Ouvrir la fenêtre principale", "Hauptfenster öffnen", "Abrir a janela principal", "Apri la finestra principale", "Открыть главное окно", "मुख्य विंडो खोलें", "Buka jendela utama", "Mở cửa sổ chính", "เปิดหน้าต่างหลัก", "Ana pencereyi aç"]),
        ("Tray.Overlay", ["显示字幕浮窗", "Show captions", "字幕を表示", "자막 표시", "Mostrar subtítulos", "Afficher les sous-titres", "Untertitel anzeigen", "Mostrar legendas", "Mostra i sottotitoli", "Показать субтитры", "कैप्शन दिखाएँ", "Tampilkan teks", "Hiện phụ đề", "แสดงคำบรรยาย", "Altyazıları göster"]),
        ("Tray.HideOverlay", ["隐藏字幕浮窗", "Hide captions", "字幕を隠す", "자막 숨기기", "Ocultar subtítulos", "Masquer les sous-titres", "Untertitel ausblenden", "Ocultar legendas", "Nascondi i sottotitoli", "Скрыть субтитры", "कैप्शन छिपाएँ", "Sembunyikan teks", "Ẩn phụ đề", "ซ่อนคำบรรยาย", "Altyazıları gizle"]),
        ("Tray.ClickThrough", ["鼠标穿透", "Click-through", "マウス透過", "클릭 통과", "Clic a través", "Clic traversant", "Klickdurchlass", "Clique através", "Clic attraverso", "Сквозной клик", "क्लिक पार", "Klik tembus", "Bấm xuyên", "คลิกทะลุ", "Tıklama geçişi"]),
        ("Tray.Start", ["开始会话", "Start session", "セッション開始", "세션 시작", "Iniciar la sesión", "Démarrer la session", "Sitzung starten", "Iniciar sessão", "Avvia sessione", "Начать сеанс", "सत्र शुरू करें", "Mulai sesi", "Bắt đầu phiên", "เริ่มเซสชัน", "Oturumu başlat"]),
        ("Tray.Stop", ["停止会话", "Stop session", "セッション停止", "세션 중지", "Detener sesión", "Arrêter la session", "Sitzung stoppen", "Parar sessão", "Interrompi sessione", "Остановить сеанс", "सत्र रोकें", "Hentikan sesi", "Dừng phiên", "หยุดเซสชัน", "Oturumu durdur"]),
        ("Tray.Exit", ["退出", "Exit", "終了", "종료", "Salir", "Quitter", "Beenden", "Sair", "Esci", "Выход", "बाहर निकलें", "Keluar", "Thoát", "ออก", "Çıkış"]),
        ("Tray.Voice.Idle", ["按键同传：待命", "Interpreter: ready", "押して通訳：待機中", "눌러서 통역: 대기", "Intérprete: listo", "Interprète : prêt", "Dolmetschen: bereit", "Intérprete: pronto", "Interprete: pronto", "Перевод: готов", "दुभाषिया: तैयार", "Penerjemah: siap", "Phiên dịch: sẵn sàng", "ล่าม: พร้อม", "Tercüman: hazır"]),
        ("Tray.Voice.Recording", ["按键同传：录音中", "Interpreter: recording", "押して通訳：録音中", "눌러서 통역: 녹음 중", "Intérprete: grabando", "Interprète : enregistrement", "Dolmetschen: Aufnahme", "Intérprete: gravando", "Interprete: registrazione", "Перевод: запись", "दुभाषिया: रिकॉर्डिंग", "Penerjemah: merekam", "Phiên dịch: đang ghi", "ล่าม: กำลังบันทึก", "Tercüman: kayıt"]),
        ("Tray.Voice.Translating", ["按键同传：翻译中", "Interpreter: translating", "押して通訳：翻訳中", "눌러서 통역: 번역 중", "Intérprete: traduciendo", "Interprète : traduction", "Dolmetschen: Übersetzung", "Intérprete: traduzindo", "Interprete: traduzione", "Перевод: перевод", "दुभाषिया: अनुवाद", "Penerjemah: menerjemahkan", "Phiên dịch: đang dịch", "ล่าม: กำลังแปล", "Tercüman: çeviri"]),
        ("Tray.Voice.Playing", ["按键同传：播放中", "Interpreter: playing", "押して通訳：再生中", "눌러서 통역: 재생 중", "Intérprete: reproduciendo", "Interprète : lecture", "Dolmetschen: Wiedergabe", "Intérprete: reproduzindo", "Interprete: riproduzione", "Перевод: воспроизведение", "दुभाषिया: चल रहा है", "Penerjemah: memutar", "Phiên dịch: đang phát", "ล่าม: กำลังเล่น", "Tercüman: oynatılıyor"]),
    ];
    let index = match lang {
        "zh-CN" => 0,
        "en-US" => 1,
        "ja-JP" => 2,
        "ko-KR" => 3,
        "es-ES" => 4,
        "fr-FR" => 5,
        "de-DE" => 6,
        "pt-BR" => 7,
        "it-IT" => 8,
        "ru-RU" => 9,
        "hi-IN" => 10,
        "id-ID" => 11,
        "vi-VN" => 12,
        "th-TH" => 13,
        "tr-TR" => 14,
        _ => 0,
    };
    table.iter().find(|row| row.0 == key).map(|row| row.1[index].to_string()).unwrap_or_else(|| key.to_string())
}
