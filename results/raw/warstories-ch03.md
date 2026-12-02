# War stories, chapter 3

## 1. A million keys passed; the broken encoding was still broken (Mac, 2026-12-02)

What happened: to see which tests guard the string terminator, I changed platodb's key encoding to FoundationDB's
tuple-layer scheme (0x00 escaped as 00 ff, but a single 0x00 terminator instead of 00 01) and ran the key tests
(results/raw/ch03-single-terminator-mac.txt).

Evidence: three of six tests failed: the byte-exact vectors (expected, the bytes changed), the random property
test (`[(Bytes([255]), Desc)] vs [(Bytes([255, 0, 97, 1]), Desc)]`: memcmp said Greater, the values said Less),
and the exhaustive test over all strings of up to three bytes from {00, 01, 'a', ff}, whose first counterexample
was the smallest possible one: `Desc, tail false: [] vs [00]`. The test of the social app's real index layout,
`users_keys_sort_by_memcmp_as_by_value` (city, joined DESC, name, id), passed with the broken encoding (100,000
keys, the default; ch03-run-mac.txt runs it with a million keys and the correct encoding).

Cause, proved: with a single terminator, the encoding of a string is a prefix of the encoding of the same string
followed by 0x00 ("" is 01 00, "\0" is 01 00 ff 00). Inverting both for a descending column keeps the prefix
relation, and memcmp sorts a prefix first, so the descending order comes out ascending for exactly these pairs.
The failure needs the string to be the last component of the key: with any component after it, the inverted tag
of the next component decides, correctly. In the users layout every string is followed by `id`, so a million keys
of that layout can never meet the bug.

Why it matters: the shape of the test data decides what a property test can find. The layout test proves that
one layout works; the exhaustive small-alphabet test, and random tuples whose last component varies, are what
guard the encoding. FoundationDB's own tuple layer has no descending encoding, so the scheme is correct for its
use; CockroachDB and Google's orderedcode use the two-byte terminator 00 01 because they invert. The research
notes (facts-vm 0a) found the "a" vs "a\0" form of the same case with a Python script; the exhaustive test shows
the shortest one.
