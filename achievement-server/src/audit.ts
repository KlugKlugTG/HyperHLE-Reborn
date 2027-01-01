/** The log of what administrators and moderators do. It can only grow. */

import type { Context, Player } from "./context";
import { type Row, now } from "./db";

/** `target` is a user, or the name of anything else. For the same batch as the
 * action itself: there is no action without its entry. */
export function audit(
    c: Context,
    actor: Player | null,
    action: string,
    target: Row | string,
    reason: string,
    detail: Row = {},
): D1PreparedStatement {
    const user = typeof target === "string" ? null : target;
    return c.db.query(
        `INSERT INTO audit_log (at, actor, actor_name, action, target, target_name, reason, detail)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)`,
        now(),
        actor?.id,
        actor?.row.username ?? "Server",
        action,
        user ? user.id : target,
        user ? user.username : target,
        reason,
        detail,
    );
}
