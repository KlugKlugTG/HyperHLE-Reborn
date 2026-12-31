// Passes on what begins with /v1/ to the server, which is a Worker of its
// own. So the website and the server have the same address: other websites
// can't use the session of a member, and nothing has to be allowed for them.
// https://developers.cloudflare.com/pages/functions/bindings/#service-bindings

export const onRequest = ({ request, env }) => env.SERVER.fetch(request);
