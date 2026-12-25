# Hydro distributed data processing example

This example uses `hydro_lang = 0.17.0-alpha.7` to run a three-member worker
cluster. Each worker filters the records assigned to its member ID, folds its
partition into a record count and sum, and sends the summary to an output
process.

Run it with:

```bash
cargo run
```

Expected output:

```text
distributed summaries:
  worker=0 records=3 sum=19
  worker=1 records=3 sum=18
  worker=2 records=3 sum=17
```
