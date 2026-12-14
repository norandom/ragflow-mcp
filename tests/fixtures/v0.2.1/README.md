# Recorded from v0.2.1

The files here hold what the Python implementation of commit `ed6c753` produces. They
were recorded on 2026-12-14 with Python 3.12 from the code of that commit, before any
change to it, and they are the reference of the Rust tests.

| File | Holds | Recorder |
|---|---|---|
| `not_found_messages.json` | the dataset-not-found message for 25 lists of names | `record_not_found_messages.py` |
| `validation.json` | what the validators of `common/validation.py` return, one call per line | `record_validation_vectors.py` |

To record again, from the repository root at commit `ed6c753`:

    uv run --locked python tests/fixtures/v0.2.1/record_not_found_messages.py
    uv run --locked python tests/fixtures/v0.2.1/record_validation_vectors.py

`validation.json` gives the answer the Rust server must give. It differs from the output
of v0.2.1 only where Requirement 8 of the rust-rewrite spec approves a change: a query
that the removed characters leave empty fails (8.4). Calls whose result differs for
another reason are left out and have unit tests instead: an ID with leading or trailing
whitespace (8.6), a boolean or `null` where an integer or a number is due (criterion 4.7),
an integer beyond 64 bits, and the file separators U+001C to U+001F, which Python trims as
whitespace and Rust keeps.
