# On a computer of your own

The server also runs without Cloudflare. It is the same program in the same
open-source runtime (`workerd`), so there are no daily limits. In exchange, the
computer, its updates, its backups and its connection are your own task.

**This is new, and made for trying things out.** Cloudflare makes the tool that
starts the runtime (Miniflare) for development, not for public servers. Use it
without real members until it has run well for a while. Nothing of the server
at Cloudflare is changed or copied.

## Installing and updating

On Debian 12, Ubuntu 22.04 or newer, as root:

    bash install-self-hosted.sh

The script is in `scripts/`; `BRANCH` and `PORT` can be set in front of it. The
same command brings it up to date. New migrations are applied at the start.

- `systemctl status hyperhle`: does it run?
- `journalctl -u hyperhle -n 50`: its last messages.
- `/var/lib/hyperhle`: the data. `secret-key` is needed to check passwords.
  Never publish it, and keep a copy at a safe place.
- `/var/lib/hyperhle/copies`: a copy of the databases for each of the last
  seven days. They are on the same disk, so save them somewhere else as well.

## The address

It only answers at `127.0.0.1:8787`. A web server with HTTPS has to be in front
of it, and has to **replace** this header. Otherwise, the limits for each address
can be avoided, or all members share them. For nginx:

    location / {
        proxy_pass http://127.0.0.1:8787;
        proxy_set_header Host $host;
        proxy_set_header CF-Connecting-IP $remote_addr;
        client_max_body_size 1m;
    }

## Removing it

    systemctl disable --now hyperhle
    rm /etc/systemd/system/hyperhle.service

The data stays in `/var/lib/hyperhle` until you delete it.
