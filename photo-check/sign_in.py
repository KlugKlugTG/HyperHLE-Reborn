# Temporary: signs the profile in the database in to the test server.
import json, sqlite3, sys
db = sqlite3.connect(sys.argv[1])
t = json.load(open(sys.argv[2]))
u = db.execute("SELECT uuid FROM profiles LIMIT 1").fetchone()[0]
for k, v in {"server": sys.argv[3], "user_name": "Alice", "access_token": t["access"], "refresh_token": t["refresh"], "cursor": "0"}.items():
    db.execute("INSERT OR REPLACE INTO meta VALUES (?, ?)", (f"{k}:{u}", v))
db.execute("INSERT OR REPLACE INTO meta VALUES ('banner_seconds', '30')")
db.commit()
db.execute("PRAGMA wal_checkpoint(TRUNCATE)")
db.close()
