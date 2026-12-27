<picture>
  <source media="(prefers-reduced-motion: reduce)" srcset="docs/brand/banner-still.webp">
  <img src="docs/brand/banner.webp" width="100%" alt="Kecks Replay">
</picture>

<p align="center">
  Speichert die letzten Sekunden aus deinem Spiel. Kein Konto, keine Cloud, kein Abo.
</p>

<p align="center">
  <img alt="Windows 10 und 11" src="https://img.shields.io/badge/Windows-10%20%7C%2011-7db4ff?style=flat-square&labelColor=0c0b10&logoColor=white">
  <img alt="Rust" src="https://img.shields.io/badge/Rust-egui-7db4ff?style=flat-square&labelColor=0c0b10&logoColor=white">
  <img alt="Adminrechte nicht nötig" src="https://img.shields.io/badge/Adminrechte-nicht%20n%C3%B6tig-7db4ff?style=flat-square&labelColor=0c0b10&logoColor=white">
  <img alt="Lizenz MIT" src="https://img.shields.io/badge/Lizenz-MIT-7db4ff?style=flat-square&labelColor=0c0b10&logoColor=white">
</p>

<p align="center">
  <a href="https://github.com/KecksKruemmel/kecks-replay/releases/latest/download/Kecks-Replay-Setup.exe"><img src="docs/brand/dl_blau.webp" height="46" alt="Kecks Replay herunterladen"></a>
  <a href="https://discord.gg/bPB3p9ranD"><img src="docs/brand/discord.webp" height="46" alt="Discord"></a>
</p>

<p align="center">Deutsch · <a href="README.en.md">English</a></p>

Ich hatte vorher Medal. Ich wollte aber nur die letzten 30 Sekunden speichern und nicht noch ein soziales Netzwerk im Hintergrund laufen haben. Also habe ich mir den Teil selbst gebaut, den ich wirklich brauche.

![Das Fenster mit allen Clips](docs/fenster.png)

## So geht es

Spiel starten, fertig. Kecks Replay merkt selbst, dass ein Spiel läuft, und hält die letzten Sekunden im Arbeitsspeicher. Erst wenn du drückst, landet etwas auf der Platte.

| Taste | |
|---|---|
| `F8` | Clip speichern |
| `F7` | Menü im Spiel |
| `F9` | Mitschnitt an und aus, für ganze Runden |
| `F10` | Foto |

Alle vier lassen sich ändern. Eine Karte am Rand zeigt kurz, was gespeichert wurde. Rechts, links oder gar nicht, wie du willst.

<p align="center"><img src="docs/overlay.png" alt="Die Karten im Spiel und das Menü" width="820"></p>

## Was drin steckt

* 10 Sekunden bis 5 Minuten zurück, bis 4K und 120 Bilder pro Sekunde
* Die Grafikkarte rechnet das Video, in HEVC, AV1 oder H.264. Kann sie ein Format nicht, nimmt es das nächste
* Spiel, Mikrofon und Sprachchat bekommen eigene Tonspuren
* **CS2:** Ab 3 Kills in einer Runde entsteht der Clip von selbst. Die Zahl kannst du ändern
* Clips ansehen, kürzen, umbenennen und mit Stern merken, direkt im Programm
* Für Discord auf unter 10 MB rechnen, danach reicht `Strg+V` im Chat
* Hochformat für Shorts und TikTok
* Kleines Wasserzeichen „Kecks Replay“ oben rechts, in den Einstellungen abschaltbar
* Alte Clips von Medal tauchen in der Liste mit auf
* 12 Themes, sechs Sprachen: Deutsch, Englisch, Französisch, Spanisch, Polnisch, Türkisch

![Die Einstellungen](docs/einstellungen.png)

## Welche Spiele

Alles aus Steam, Epic, Xbox, EA, Riot, GOG, Rockstar und Ubisoft, dazu Minecraft, Roblox und FiveM. Fehlt eins, trägst du es in den Einstellungen ein.

Kecks Replay nimmt das Fenster über die normale Aufnahme von Windows auf. Es hängt sich nicht ins Spiel und liest keinen Speicher. Die Kills in CS2 kommen über Game State Integration, das ist die offizielle Schnittstelle von Valve. Dafür legt das Programm eine kleine Datei in den CS2-Ordner.

## Installieren

1. [`Kecks-Replay-Setup.exe`](https://github.com/KecksKruemmel/kecks-replay/releases/latest/download/Kecks-Replay-Setup.exe) laden und starten.
2. Auf „Installieren“ drücken.

Das Setup installiert nur für dein Konto. Zum Aktualisieren startest du einfach das neue Setup, Clips und Einstellungen bleiben. Entfernen geht über die Windows-Einstellungen unter Apps.

Ohne Installation geht es auch: [`Kecks-Replay.exe`](https://github.com/KecksKruemmel/kecks-replay/releases/latest/download/Kecks-Replay.exe) in einen Ordner legen und starten.

> [!NOTE]
> Die Dateien sind nicht signiert, deshalb warnt Windows beim ersten Start vielleicht. Die Prüfsummen stehen beim Release in `SHA256SUMS`. Wenn du mir nicht traust, bau es selbst.

## Gut zu wissen

* **Sprachchat** ist am Anfang aus. Wenn du ihn einschaltest, sag deinen Freunden vorher Bescheid, dass du sie mit aufnimmst.
* **Mitschnitt mit HEVC:** Stürzt der PC mittendrin ab, ist diese Aufnahme weg. Mit H.264 oder AV1 bleibt sie bis kurz vor dem Absturz erhalten.
* **Windows 10** malt um aufgenommene Fenster immer einen gelben Rand. Dort nimmt Kecks Replay deshalb den Bildschirm auf und schneidet das Spiel heraus. Der Mauszeiger fehlt dann im Clip, und Benachrichtigungen über dem Spiel können darin landen.
* Getestet habe ich nur unter Windows 11 mit einer AMD-Karte (RX 7900 XTX).

## Datenschutz

Das Programm geht nicht ins Internet. Es lauscht nur auf dem eigenen PC (`127.0.0.1`, Port 12773), damit CS2 seine Kills melden kann. Clips liegen in `Videos\Kecks Replay`, bis du sie selbst weitergibst.

## Selbst bauen

Du brauchst [Rust](https://rustup.rs) mit den Build Tools von Visual Studio.

```bat
cargo test
cargo build --release -p kecks-replay
cargo build --release -p kecks-replay-setup
```

Die Reihenfolge ist wichtig, das Setup packt das fertige Programm ein.

## Befehle

Läuft das Programm schon, schickt ein zweiter Aufruf nur den Befehl. Praktisch für Stream Deck oder Skripte.

```bat
"Kecks Replay.exe" clip
"Kecks Replay.exe" mitschnitt
"Kecks Replay.exe" foto
"Kecks Replay.exe" menue
"Kecks Replay.exe" ende
```

## Hilfe

Fragen oder Ideen? Komm auf den [Discord](https://discord.gg/bPB3p9ranD).

## Lizenz

[MIT](LICENSE)
