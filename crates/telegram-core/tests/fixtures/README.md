`synthetic-tone.opus` is a locally generated one-second mono Opus/Ogg diagnostic tone with a single impulse, encoded at 48 kHz using authenticated Debian libopus 1.5.2 and libogg 1.3.5. It is synthetic test data, not a recording or music. SHA-256: `6dcadce7ee0c098956ae1f72db213bde0a9336474c54e304e310a30f5c266124`. Native decoder tests read it only in memory; ALSA tests use only the null PCM.

`synthetic-bars.mp4` is a locally generated silent 160×90 MP4/H.264 diagnostic clip: 24 moving red, green, blue and yellow color-bar frames at 12 fps, exactly 2 seconds. It was encoded in memory with authenticated Debian FFmpeg 7.1.5 and x264 0.164. No external media, soundtrack, or recording. SHA-256: `43377b47898abadef1998a61e0ee848708dd743c926bfb118e9688ae77968b5e`.

`synthetic-bars-audio.mp4` contains the same locally generated moving bars plus an AAC-encoded mono silence track. It verifies that a present AAC silence track is identified as audible-capable, not mislabeled as a video-only stream. SHA-256: `5f2a3366ec3fd6c116f88e4f499151878b99c7bee2acd953a36916d52c2ea06a`.

`synthetic-av-sync.mp4` is a locally generated 160×90 MP4 with 48 moving H.264 color-bar frames at 25 fps and a 32 kHz mono AAC diagnostic 997 Hz tone plus one impulse, 1.92 seconds. It is synthetic test signal, not music or a recording. SHA-256: `21dcc6d44369c74b90f945631528ab1ae2446ce210e1f90175de2feb857130ab`.

`synthetic-voice.ogg` is a locally generated mono 48 kHz Opus/Ogg signal, 49,234 samples of amplitude-varying 997 Hz diagnostic tone with one impulse. Exact preskip/final granule trim was verified using authenticated libopus 1.5.2/libogg 1.3.5/libopusfile 0.12. SHA-256: `73b35f825ec803898ac01abb894bbfe31540982a2d0ee63cc87216d920f580b4`. `synthetic-voice-waveform.bin` contains its 100 amplitude levels packed into 63 bytes (5 bits each, little-endian bit offset, unused bits zero), SHA-256 `81cfce470cbdbc76a91286016b6e5d361d284d65ab26e8c83f0421a10d83091c`. No user recording, music or physical microphone.

- `synthetic-animated-sticker.webp`: locally generated two 8×8 RGBA color frames (100 ms each), lossless WebP animation; used to prove static sticker decoding rejects actual animated input. No external artwork.

* `synthetic-video-note.mp4`: original 160×160, 10 fps, 2-second silent H.264
  test pattern generated with `ffmpeg -f lavfi -i testsrc2=size=160x160:rate=10:duration=2 -an -c:v libx264 -pix_fmt yuv420p -threads 1 -movflags +faststart -map_metadata -1`.
  No camera, microphone, network or user recording. Used to verify exact
  square video-note decoder metadata, rounded pixels and deliberate playback.
