# Costs and limits

**The normal setup costs nothing, forever, and needs no bank card.** It uses
the free plans of Cloudflare and GitHub, which aren't trials. If a limit is
reached, Cloudflare answers with an error until the next day, and doesn't send
a bill. The numbers here are from Cloudflare's documentation in December 2026.
A company can change its offers, which is why [everything can be
moved](backups.md#moving-to-another-host).

| | Free | What 10 active players use |
|---|---|---|
| Requests to the server | 100,000 per day | a player who plays or has the website open for 3 hours: about 600 |
| Database, rows read | 5,000,000 per day | depends on the pages; watched, see below |
| Database, rows written | 100,000 per day | a few thousand |
| Size of a database | 500 MB, 10 databases | a few MB per year without photos |
| Computing time | 10 ms per request | |
| Files of the website | no limit | |

Sources: [Workers](https://developers.cloudflare.com/workers/platform/limits/),
[D1](https://developers.cloudflare.com/d1/platform/limits/),
[Pages](https://developers.cloudflare.com/pages/functions/pricing/).

## Safeguards

- HyperHLE and the website ask rarely: every 60 seconds during a game and every
  20 seconds while the website is visible, and not at all in the background.
- The server counts what it uses. "Administration" shows it. At 70 % of a
  limit, the administrators get a notification. At 85 %, everybody is asked to
  poll less often, and there are no new photos until the next day.
- Photos are made smaller on the member's device, to WebP with at most 300 KB.
  The server refuses larger ones. Their database has room for about 330 MB of
  photos. That is more than 1,000 of the largest size.
- The computing time is why passwords are hashed on the member's device (with
  Argon2id, as OWASP recommends) and why backups are made in small steps.

## Photos in R2: optional, and needs your decision

You asked for Cloudflare R2 for photos. **R2 can only be turned on with a
payment method**, in a "checkout flow" for a pay-as-you-go subscription, and
**what goes beyond the free part is billed**: $0.0185 per GB and month from
January 2027, and more for very many requests ([prices](https://developers.cloudflare.com/r2/pricing/)).
The free part is 10 GB, 1 million writes and 10 million reads per month.

Because you don't want paid services without your consent, R2 is **off**.
Photos are in a second free D1 database instead, and the website shows no
difference. If you want R2 later:

1. Turn on R2 in Cloudflare's dashboard. This is the step with the payment
   method.
2. `npx wrangler r2 bucket create hyperhle-images`
3. Remove the `//` in front of `"r2_buckets"` in `wrangler.jsonc`, and publish.

New photos are then stored in R2. Those from before stay where they are and
still work. The server stops accepting photos at 8 GB, before the free 10 GB
end, but only you can see at Cloudflare what is really billed.
