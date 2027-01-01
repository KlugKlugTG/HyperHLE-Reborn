// Prints 32 random bytes in base64, for SECRET_KEY or BACKUP_KEY.
import { randomBytes } from "node:crypto";
console.log(randomBytes(32).toString("base64"));
