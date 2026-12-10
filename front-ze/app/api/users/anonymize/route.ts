import { forwardAnonymize } from "lib/anonymizeProxy";

export const GET = () => forwardAnonymize(async authorization => ['/accounts/me/anonymize', {
    method: "GET",
    headers: { "Authorization": authorization },
}]);

export const POST = (req: Request) => forwardAnonymize(async authorization => {
    const { community_id, anonymize, hide_location, user_id } = await req.json();

    const target = user_id ? encodeURIComponent(String(user_id)) : 'me';
    return [`/accounts/${target}/anonymize`, {
        method: "POST",
        headers: { "Content-Type": "application/json", "Authorization": authorization },
        body: JSON.stringify({ community_id, anonymize, hide_location }),
    }];
});
