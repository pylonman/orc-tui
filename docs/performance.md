# Performance over time

How fast each release is, from 0.9.0 to 1.7.0, and what has changed since. Measured 2026-12-21, and the
latest figures 2026-12-24 to 2027-01-01.

Since the first release, searching the whole library has become about 81 times faster, and everything else
measured here 3.5 to 14 times faster. Memory use is a little lower than at the start.

## Main steps

Times in ms, lower is better.

| | 0.9.0 | 0.9.1 | 1.0.0 | 1.2.0 | 1.3.7 | 1.6.0 | 1.6.5 | 1.7.0 | After #178 | Faster since 0.9.0 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Search all books for "Galt" | 1,567 | 93.3 | 77.5 | 44.5 | 19.3 | 20.9 | 17.3 | 5.5 | 19.2 | 81× |
| Lay out every chapter | 967 | 782 | 791 | 337 | 198 | 204 | 94.7 | 68.3 | 68.6 | 14× |
| Open the longest chapter | 36.5 | 30.3 | 30.2 | 14.6 | 8.2 | 9.5 | 4.4 | 2.9 | 2.9 | 13× |
| Decode every chapter | 124 | 122 | 122 | 74.9 | 32.7 | 34.7 | 22.3 | 15.9 | 16.0 | 7.7× |
| Open the CD | 32.6 | 29.8 | 29.6 | 29.9 | 15.6 | 17.3 | 11.0 | 9.8 | 9.2 | 3.5× |

Laying out or decoding every chapter at once is only a way to measure: while reading, the app does
one chapter at a time. A search does decode every chapter.

## What made the difference

- **0.9.1:** search went from 1.6 seconds to 93 ms. Threads take chapters from a shared queue, at most
  8 threads are used, and each reuses its memory (#3, #4). Layout stopped copying most text a
  character at a time (#2).
- **0.99.2:** search uses at most 4 threads (#31). In the Linux release that made it faster too, 94 to 78 ms.
- **1.0.1 and 1.1.0:** the decoder and layout copy less text (#53, #61).
- **1.2.0:** the Linux release uses mimalloc instead of musl's own memory allocator (#72). Layout took
  half as long, but memory use rose from 18 to 76 MB.
- **1.3.6:** faster search and layout (#101). Opening the CD took about twice as long in this release, 58 ms;
  1.3.7 came out the same day without the problem.
- **1.3.7:** decoding took less than half as long, and opening the CD about half as long as before 1.3.6.
  Short pieces of text are copied as fixed-size blocks, and text is scanned several bytes at a time
  (#103, #105, #107, #108).
- **1.5.0:** memory that's no longer needed goes back to the system (#113): 60 to 16 MB.
- **1.6.5:** opening and decoding work through several items at a time (#151), and layout copies whole
  stretches of a line instead of single words (#152). Then the lists in a laid-out chapter were made to
  fit what they hold (#155): with the longest chapter open, the app holds 20.7 MB instead of 24.3, and
  layout takes about 12% less time. A typical chapter only ever added about 0.1 MB. Last,
  text is converted to UTF-8 as its phrases are expanded, not a string at a time afterwards (#156):
  decoding takes about 24% less time and searching 10% less. Altogether, opening the CD takes 36% less
  time than in 1.6.0, decoding 36% less, the longest chapter and layout 54% less and searching 17% less.
- **1.7.0:** a chapter's text is kept in one piece (#158), and the lines on screen point into it instead of
  holding copies (#160). A search takes a quick look at each paragraph first and skips the ones that can't match (#159).
  With so many fewer allocations, the Linux release no longer needs mimalloc (#161). Where the words are on
  their lines is worked out only for what's on screen, when there's something to highlight (#165). Phrases are
  expanded straight into the chapter's text (#169), and the quick look at each paragraph checks the whole
  query, not just two of its letters (#170). Searching takes about two thirds less time than in 1.6.5, and
  decoding, layout and the longest chapter about 30% less. With the longest chapter open, the app holds
  15.7 MB instead of 20.5.
- **Since 1.7.0:** search uses one thread instead of up to four (#175). Now that it skips most paragraphs,
  one is quick enough, and the code is simpler. A search takes 19 ms instead of 5.5, about as long as 1.6.5
  took with four threads. Nothing else has changed by more than noise.

## Every release

Times in ms. Memory is what the app holds after opening the CD, in MB.

| Release | Date | Open the CD | Decode every chapter | Lay out every chapter | Longest chapter | Search "Galt" | Memory |
|---|---|---:|---:|---:|---:|---:|---:|
| 0.9.0 | 2026-10-13 | 32.6 | 124 | 967 | 36.5 | 1,567 | 15.9 |
| 0.9.1 | 2026-10-13 | 29.8 | 122 | 782 | 30.3 | 93.3 | 15.4 |
| 0.9.2 | 2026-10-13 | 30.9 | 126 | 759 | 29.8 | 93.6 | 15.6 |
| 0.9.3 | 2026-10-15 | 30.0 | 125 | 775 | 30.4 | 92.7 | 16.2 |
| 0.9.4 | 2026-10-16 | 30.5 | 124 | 761 | 30.2 | 93.5 | 16.1 |
| 0.9.5 | 2026-10-17 | 30.0 | 123 | 781 | 30.6 | 93.6 | 14.9 |
| 0.9.6 | 2026-10-17 | 31.9 | 123 | 767 | 30.2 | 94.0 | 15.9 |
| 0.99.0 | 2026-10-23 | 32.0 | 123 | 782 | 30.2 | 93.4 | 15.5 |
| 0.99.1 | 2026-10-26 | 31.3 | 120 | 783 | 30.8 | 94.1 | 15.6 |
| 0.99.2 | 2026-10-26 | 31.0 | 125 | 787 | 30.2 | 77.6 | 15.5 |
| 0.99.3 | 2026-10-28 | 29.8 | 122 | 782 | 30.8 | 78.1 | 15.3 |
| 0.99.4 | 2026-10-28 | 29.6 | 124 | 774 | 31.0 | 78.1 | 15.5 |
| 0.99.9 | 2026-11-01 | 29.8 | 122 | 767 | 30.2 | 77.2 | 15.6 |
| 1.0.0 | 2026-11-02 | 29.6 | 122 | 791 | 30.2 | 77.5 | 16.0 |
| 1.0.1 | 2026-11-03 | 31.4 | 108 | 752 | 30.4 | 68.7 | 16.7 |
| 1.0.2 | 2026-11-06 | 31.6 | 111 | 761 | 30.3 | 68.3 | 16.8 |
| 1.0.3 | 2026-11-07 | 31.6 | 109 | 770 | 30.1 | 68.7 | 16.6 |
| 1.1.0 | 2026-11-15 | 31.9 | 108 | 660 | 26.4 | 61.0 | 17.7 |
| 1.1.5 | 2026-11-20 | 31.9 | 105 | 667 | 26.4 | 60.6 | 18.0 |
| 1.2.0 | 2026-11-21 | 29.9 | 74.9 | 337 | 14.6 | 44.5 | 76.1 |
| 1.2.5 | 2026-11-21 | 29.9 | 75.1 | 323 | 13.9 | 45.5 | 76.1 |
| 1.3.0 | 2026-11-24 | 31.2 | 76.7 | 328 | 14.7 | 45.5 | 76.1 |
| 1.3.1 | 2026-11-24 | 30.0 | 81.3 | 329 | 14.0 | 46.5 | 76.1 |
| 1.3.5 | 2026-12-04 | 30.1 | 75.7 | 320 | 13.8 | 45.5 | 76.1 |
| 1.3.6 | 2026-12-07 | 57.9 | 75.0 | 240 | 11.1 | 30.6 | 76.1 |
| 1.3.7 | 2026-12-07 | 15.6 | 32.7 | 198 | 8.2 | 19.3 | 60.1 |
| 1.4.0 | 2026-12-11 | 16.1 | 35.4 | 200 | 8.0 | 20.8 | 60.1 |
| 1.5.0 | 2026-12-13 | 17.8 | 34.9 | 218 | 9.4 | 20.2 | 16.4 |
| 1.5.1 | 2026-12-13 | 17.0 | 34.9 | 216 | 9.3 | 21.0 | 14.8 |
| 1.6.0 | 2026-12-19 | 17.3 | 34.7 | 204 | 9.5 | 20.9 | 14.8 |
| After #153 | 2026-12-21 | 10.9 | 28.6 | 109 | 5.5 | 18.7 | 14.8 |
| After #155 | 2026-12-24 | 10.7 | 29.3 | 95.2 | 4.7 | 18.9 | 14.8 |
| 1.6.5 | 2026-12-24 | 11.0 | 22.3 | 94.7 | 4.4 | 17.3 | 14.7 |
| After #161 | 2026-12-24 | 9.3 | 22.3 | 72.8 | 3.3 | 11.7 | 14.4 |
| After #165 | 2026-12-25 | 9.4 | 21.8 | 67.3 | 3.1 | 11.4 | 14.4 |
| 1.7.0 | 2026-12-29 | 9.8 | 15.9 | 68.3 | 2.9 | 5.5 | 14.4 |
| After #178 | 2027-01-01 | 9.2 | 16.0 | 68.6 | 2.9 | 19.2 | 14.4 |

## How it was measured

- Every release was built from its tag for musl, as the Linux download is, with the same compiler
  (Rust 1.100.1) and the dependency versions in its own `Cargo.lock`. The downloads themselves were
  built with the compilers of their time, so they may differ a little.
- The same small benchmark was added to a scratch copy of each. It isn't part of the app.
- Each figure is the median of 7 rounds, on a Ryzen 7 9800X3D with the CD's own `OBJ.aaa` and `CNT.IDX`.
  Differences under about 10% can be noise.
- The last six rows were measured three to eleven days after the rest, with the benchmark written again. Each
  time, the code before the change was measured beside it as a check, and came within 7% of the row above. The
  last five rows are the medians of 9 rounds, and the last three were built with Rust 1.101.0.
- "After #153" and "After #155" are steps on the way to 1.6.5, and "After #161" and "After #165" on the way to
  1.7.0. "After #178" is what has changed since. None of them are releases. The date given for 1.7.0 is the
  day it was measured.
- "Longest chapter" is decoding it and laying it out: 11,184 lines at 96 columns.
- Every release found the same chapters, paragraphs, lines and matches.
- Not measured: Windows, macOS, reduced memory mode, and drawing the screen.
