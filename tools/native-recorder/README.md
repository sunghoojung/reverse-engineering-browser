# Recording stream writer check

`tools/check-native-recorder.sh` takes the real writer out of V8 patch
`0028-record-one-stream-per-isolate` and runs it without V8. The stand-ins in
this folder replace V8's macros, and an atomic that kills the writer after any
chosen store replaces `std::atomic`.

It checks [the stream contract](../../protocol/native-recording-stream-v1.md)
where a browser test cannot: for every single store of hundreds of random
streams, in rings of 2 to 15 words, what a recorder finds after a kill there is
an exact prefix of the stream. It also ends streams at every word and counts
that no word is both missing and unreported.

It does not check that V8 compiles with the patch or that anything calls the
writer. The native V8 job does that.
