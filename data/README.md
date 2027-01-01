# Market data

Put Nasdaq ITCH 5.0 sample files here. Everything in this folder except this note is ignored by git.

Files: <https://emi.nasdaq.com/ITCH/Nasdaq%20ITCH/>

The server can be slow. This resumes if it stops:

```bash
curl -C - -o data/12302019.NASDAQ_ITCH50.gz "https://emi.nasdaq.com/ITCH/Nasdaq%20ITCH/12302019.NASDAQ_ITCH50.gz"
```
