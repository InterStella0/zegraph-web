import { forwardAnonymize } from "lib/anonymizeProxy";

export const POST = (req: Request) => forwardAnonymize(async authorization => {
    const { anonymize, hide_location, user_id } = await req.json();

    const target = user_id ? encodeURIComponent(String(user_id)) : 'me';
    return [`/accounts/${target}/anonymize/global`, {
        method: "POST",
        headers: { "Content-Type": "application/json", "Authorization": authorization },
        body: JSON.stringify({ anonymize, hide_location }),
    }];
});
