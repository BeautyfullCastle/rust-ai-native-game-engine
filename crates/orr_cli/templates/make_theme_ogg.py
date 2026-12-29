"""Writes theme.ogg: the background music of the games that `orr new` makes.

Eight bars at 120 beats a minute (16 seconds) of soft plucked notes over four chords. Notes that ring past
the end go on at the start, so the loop has no gap. 44100 Hz, mono.

The music is made only from these numbers (no recording, no sample library), so it has no author
besides this repository and no license to keep: it is released under CC0 1.0 (public domain).

Run: python crates/orr_cli/templates/make_theme_ogg.py   (needs ffmpeg with libvorbis)
"""
import math
import struct
import subprocess
from pathlib import Path

RATE = 44_100
BEAT = RATE // 2
BARS = 8
LENGTH = BARS * 4 * BEAT
PEAK = 0.5

# One bar each: the bass note and the four notes of the arpeggio, as MIDI numbers.
CHORDS = [
    (48, (60, 64, 67, 72)),  # C
    (45, (57, 60, 64, 69)),  # A minor
    (41, (57, 60, 65, 69)),  # F
    (43, (59, 62, 67, 71)),  # G
]
PATTERN = (0, 1, 2, 3, 2, 1, 2, 1)  # eighth notes
# The melody of the second half: (beat, MIDI number, beats).
MELODY = [(16, 76, 1.5), (17.5, 79, 0.5), (18, 76, 2), (20, 72, 1.5), (21.5, 74, 0.5), (22, 76, 2),
          (24, 77, 1.5), (25.5, 76, 0.5), (26, 72, 2), (28, 74, 1.5), (29.5, 71, 0.5), (30, 74, 2)]


def add_note(track: list[float], beat: float, midi: int, beats: float, volume: float, bright: float) -> None:
    hz = 440.0 * 2.0 ** ((midi - 69) / 12.0)
    start, seconds = int(beat * BEAT), beats * BEAT / RATE + 0.6
    for i in range(int(seconds * RATE)):
        t = i / RATE
        shape = min(t / 0.008, 1.0) * math.exp(-3.0 * t / seconds) * min((seconds - t) / 0.05, 1.0)
        wave = math.sin(math.tau * hz * t) + bright * math.exp(-6.0 * t) * math.sin(math.tau * 2.0 * hz * t)
        track[(start + i) % LENGTH] += volume * shape * wave


def main() -> None:
    track = [0.0] * LENGTH
    for bar in range(BARS):
        bass, notes = CHORDS[bar % len(CHORDS)]
        add_note(track, bar * 4, bass, 2, 0.5, 0.3)
        add_note(track, bar * 4 + 2, bass, 2, 0.35, 0.3)
        for step, index in enumerate(PATTERN):
            add_note(track, bar * 4 + step / 2, notes[index], 0.5, 0.22, 0.5)
    for beat, midi, beats in MELODY:
        add_note(track, beat, midi, beats, 0.3, 0.25)
    scale = PEAK / max(abs(s) for s in track)
    pcm = struct.pack(f"<{LENGTH}h", *(round(s * scale * 32767) for s in track))
    path = Path(__file__).with_name("theme.ogg")
    command = ["ffmpeg", "-v", "error", "-y", "-f", "s16le", "-ar", str(RATE), "-ac", "1", "-i", "-",
               "-c:a", "libvorbis", "-q:a", "3", "-map_metadata", "-1", "-fflags", "+bitexact", "-flags", "+bitexact", str(path)]
    subprocess.run(command, input=pcm, check=True)
    print(f"{path}: {LENGTH} frames, {path.stat().st_size} bytes")


if __name__ == "__main__":
    main()
