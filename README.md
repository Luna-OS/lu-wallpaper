<p align="center"><img src="assets/icon.png" width="96" alt=""></p>

# Lu Wallpaper

Animierte Desktop-Hintergründe für Windows 10 und 11: Videos, GIFs, Bilder, Webseiten und Programme. Ein Nachbau von [Lively Wallpaper](https://github.com/rocksdanister/lively), komplett neu in Rust geschrieben, mit dem Ziel, im Hintergrund so wenig wie möglich zu verbrauchen.

<p align="center"><img src="docs/window.png" width="860" alt="Das Fenster von Lu Wallpaper"></p>

## Was es kann

- **Wallpaper aller Art**
  - Videos (alles, was Windows abspielen kann: MP4, MKV, WebM …), GIFs und Bilder
  - Webseiten und HTML-Wallpaper, YouTube, Shadertoy, auch mit Audio-Visualisierung, Systemwerten und laufendem Musiktitel
  - Programme wie Unity- oder Godot-Wallpaper
- **Mehrere Monitore**: jeder für sich, eins über alle oder überall das gleiche
- **Anpassen**: Helligkeit, Kontrast, Sättigung, Farbton, Tempo … und alle Regler, die ein Lively-Wallpaper mitbringt
- **Pausiert von selbst**, wenn ein Fenster den Desktop verdeckt, im Energiesparmodus, bei Remotedesktop oder bei Programmen deiner Wahl
- **Interaktiv**: Webseiten und Programme reagieren auf Maus und auf Wunsch auf die Tastatur
- **Bildschirmschoner**, **Kommandozeile**, Deutsch und Englisch
- **Versteht Lively**: ZIP-Pakete, `LivelyInfo.json`, `LivelyProperties.json`, die JavaScript-Schnittstelle. Deine vorhandene Lively-Bibliothek wird mit angezeigt (nur lesend).

## Installieren

1. `lu-wallpaper-…-setup.exe` von den [Releases](https://github.com/Luna-OS/lu-wallpaper/releases) laden und starten
2. *Installieren* klicken und dem Mond beim Aufgehen zusehen

![Installation](docs/setup.webp)

Administratorrechte braucht es nicht. Ein Update geht genauso, Wallpaper und Einstellungen bleiben dabei. Entfernt wird das Programm in den Windows-Einstellungen unter *Apps*. Windows warnt beim ersten Start vielleicht, weil die Datei nicht signiert ist: *Weitere Informationen* → *Trotzdem ausführen*.

Wer nichts installieren will, nimmt das ZIP, entpackt es irgendwohin und startet `lu-wallpaper.exe`. Für Skripte: `lu-wallpaper-…-setup.exe --silent`, dazu bei Bedarf `--folder <Ordner>`, `--no-autostart` und `--desktop-icon`.

Webseiten brauchen die [WebView2-Laufzeit](https://developer.microsoft.com/microsoft-edge/webview2/), die ist bei Windows 11 und aktuellem Windows 10 schon dabei. Die „N“-Editionen von Windows brauchen für Videos das Media Feature Pack. Codecs, die Windows nicht mitbringt (je nach PC HEVC oder AV1), gibt es im Microsoft Store.

Als **Bildschirmschoner**: Rechtsklick auf `Lu Wallpaper.scr` im Programmordner → *Installieren*. Die Datei muss dort bleiben. Der Installer legt das Programm nach `%LOCALAPPDATA%\Programs\Lu Wallpaper`.

Einstellungen und Bibliothek liegen in `%LOCALAPPDATA%\Lu Wallpaper`.

## Warum es weniger verbraucht

| | Lively | Lu Wallpaper |
| --- | --- | --- |
| Hintergrundprozess | .NET-Programm | ein kleines Rust-Programm |
| Videos und GIFs | eigener Prozess je Wallpaper, normalerweise mpv | im selben Prozess, die Bilder verlassen die Grafikkarte nicht |
| Merkt, dass der Desktop verdeckt ist | schaut zweimal pro Sekunde nach | Windows meldet es, dazwischen passiert nichts |
| Pausiertes Video | Player bleibt geöffnet | keine Rechenzeit, nach 20 Sekunden wird auch der Decoder freigegeben |
| Gleiches Wallpaper auf mehreren Monitoren | läuft mehrfach | wird einmal dekodiert |
| Verdeckte Webseite | wird angehalten | wird angehalten und gibt Speicher frei |
| Fenster | WinUI | wird nur gestartet, wenn man es öffnet |

Gemessen mit demselben 1080p-Video (30 Bilder/s) auf demselben Rechner, Lively 2.2.1.0:

| | Lively | Lu Wallpaper |
| --- | ---: | ---: |
| Arbeitsspeicher, Video läuft | 251 MB | 114 MB |
| Arbeitsspeicher, Desktop verdeckt | 248 MB | 7 MB |
| CPU, Video läuft (100 % = ein Kern) | 391 % | 54 % |
| CPU, Desktop verdeckt | 0 % | 0 % |

Zur Einordnung: Der Testrechner ist ein Server **ohne Grafikkarte**, die CPU muss dort auch das Bild berechnen. Auf einem normalen PC übernimmt das die Grafikkarte, dann brauchen beide viel weniger CPU und der Abstand ist kleiner. Die Messung läuft in der CI ([`compare.yml`](.github/workflows/compare.yml)) und lässt sich mit `scripts/compare-with-lively.ps1` wiederholen.

## Kommandozeile

```
lu set <Datei|Adresse|ID|random>    Wallpaper setzen
lu close                            Wallpaper schließen
lu list                             Bibliothek anzeigen
lu prop brightness=20               Eigenschaften ändern
lu volume +10                       Lautstärke
lu pause | play | toggle            Wiedergabe
lu status --json                    für Skripte
```

`lu help` zeigt alles. Die Befehle von Livelys Kommandozeile (`setwp --file …`, `closewp`, `setprop` …) funktionieren auch.

## Was fehlt

- Die Online-Galerie von Lively. Pakete kannst du von dort als ZIP laden und ins Fenster ziehen.
- KI-Tiefen-Wallpaper, Taskleisten-Effekte und automatische Updates
- Echte Pausen für **Programme**: Sie bekommen niedrigste Priorität und werden versteckt, wenn sie keiner sieht, aber anhalten kann man ein fremdes Programm nicht gefahrlos.

## Selbst bauen

Rust ab 1.95 und die Visual Studio Build Tools, dann:

```powershell
cargo build --release
./scripts/package.ps1     # legt alles in dist/lu-wallpaper ab und baut daraus dist/lu-wallpaper-setup.exe
```

Engine, Kommandozeile und Fenster laufen zum Entwickeln auch unter Linux, dort nur ohne sichtbares Wallpaper.

| Ordner | Inhalt |
| --- | --- |
| `crates/lu-core` | Formate, Einstellungen, Pausen-Regeln, Verbindung zwischen den Programmen |
| `crates/lu-daemon` | Hintergrundprozess `lu-wallpaper.exe`; alles für Windows in `src/windows` |
| `crates/lu-ui` | Fenster `lu-wallpaper-ui.exe`; Installer in `src/setup` |
| `crates/lu-cli` | Kommandozeile `lu.exe` |
| `crates/lu-screensaver` | Starter für den Bildschirmschoner |

`scripts/smoke-test.ps1` startet das fertige Programm auf einem echten Desktop und prüft, was auf dem Bildschirm zu sehen ist. Die CI macht das bei jeder Änderung auf zwei Windows-Versionen.

## Lizenz

[GPL-3.0](LICENSE), wie Lively. Lively Wallpaper stammt von rocksdanister und der Lively-Community; dieses Projekt gehört nicht dazu.
