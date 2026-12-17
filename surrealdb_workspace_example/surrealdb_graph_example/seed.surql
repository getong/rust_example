BEGIN TRANSACTION;

UPSERT person:alice SET name = 'Alice';
UPSERT person:bob SET name = 'Bob';
UPSERT person:blake SET name = 'Blake';
UPSERT person:carol SET name = 'Carol';
UPSERT person:casey SET name = 'Casey';
UPSERT person:dave SET name = 'Dave';
UPSERT person:drew SET name = 'Drew';
UPSERT person:erin SET name = 'Erin';
UPSERT person:ellis SET name = 'Ellis';
UPSERT person:frank SET name = 'Frank';
UPSERT person:flynn SET name = 'Flynn';
UPSERT person:grace SET name = 'Grace';
UPSERT person:greta SET name = 'Greta';
UPSERT person:heidi SET name = 'Heidi';
UPSERT person:harper SET name = 'Harper';
UPSERT person:ivan SET name = 'Ivan';
UPSERT person:iris SET name = 'Iris';
UPSERT person:judy SET name = 'Judy';

UPSERT company:acme SET name = 'Acme';
UPSERT company:orbit SET name = 'Orbit';
UPSERT city:beijing SET name = 'Beijing';
UPSERT city:shanghai SET name = 'Shanghai';

DELETE follows;
DELETE works_at;
DELETE located_in;

RELATE person:alice->follows:alice_bob->person:bob SET relationship = 'friend', since = 2020;
RELATE person:bob->follows:bob_carol->person:carol SET relationship = 'friend', since = 2021;
RELATE person:carol->follows:carol_dave->person:dave SET relationship = 'friend', since = 2022;
RELATE person:dave->follows:dave_erin->person:erin SET relationship = 'friend', since = 2023;
RELATE person:erin->follows:erin_frank->person:frank SET relationship = 'friend', since = 2024;
RELATE person:frank->follows:frank_grace->person:grace SET relationship = 'friend', since = 2024;
RELATE person:grace->follows:grace_heidi->person:heidi SET relationship = 'friend', since = 2025;
RELATE person:heidi->follows:heidi_ivan->person:ivan SET relationship = 'friend', since = 2025;
RELATE person:ivan->follows:ivan_judy->person:judy SET relationship = 'friend', since = 2026;

RELATE person:alice->follows:alice_blake->person:blake SET relationship = 'colleague', since = 2018;
RELATE person:blake->follows:blake_casey->person:casey SET relationship = 'mentor', since = 2019;
RELATE person:casey->follows:casey_drew->person:drew SET relationship = 'colleague', since = 2020;
RELATE person:drew->follows:drew_ellis->person:ellis SET relationship = 'mentor', since = 2021;
RELATE person:ellis->follows:ellis_flynn->person:flynn SET relationship = 'colleague', since = 2022;
RELATE person:flynn->follows:flynn_greta->person:greta SET relationship = 'mentor', since = 2023;
RELATE person:greta->follows:greta_harper->person:harper SET relationship = 'colleague', since = 2024;
RELATE person:harper->follows:harper_iris->person:iris SET relationship = 'mentor', since = 2025;
RELATE person:iris->follows:iris_judy->person:judy SET relationship = 'colleague', since = 2026;

RELATE person:bob->follows:bob_casey->person:casey SET relationship = 'colleague', since = 2021;
RELATE person:blake->follows:blake_carol->person:carol SET relationship = 'mentor', since = 2020;
RELATE person:carol->follows:carol_drew->person:drew SET relationship = 'mentor', since = 2022;
RELATE person:casey->follows:casey_dave->person:dave SET relationship = 'colleague', since = 2021;
RELATE person:dave->follows:dave_ellis->person:ellis SET relationship = 'colleague', since = 2023;
RELATE person:drew->follows:drew_erin->person:erin SET relationship = 'mentor', since = 2022;
RELATE person:erin->follows:erin_flynn->person:flynn SET relationship = 'mentor', since = 2024;
RELATE person:ellis->follows:ellis_frank->person:frank SET relationship = 'colleague', since = 2023;
RELATE person:frank->follows:frank_greta->person:greta SET relationship = 'colleague', since = 2024;
RELATE person:flynn->follows:flynn_grace->person:grace SET relationship = 'mentor', since = 2024;
RELATE person:grace->follows:grace_harper->person:harper SET relationship = 'mentor', since = 2025;
RELATE person:greta->follows:greta_heidi->person:heidi SET relationship = 'colleague', since = 2024;
RELATE person:heidi->follows:heidi_iris->person:iris SET relationship = 'colleague', since = 2025;
RELATE person:harper->follows:harper_ivan->person:ivan SET relationship = 'mentor', since = 2025;

RELATE person:erin->follows:erin_bob->person:bob SET relationship = 'colleague', since = 2024;
RELATE person:grace->follows:grace_carol->person:carol SET relationship = 'mentor', since = 2025;
RELATE person:ivan->follows:ivan_frank->person:frank SET relationship = 'colleague', since = 2026;
RELATE person:judy->follows:judy_alice->person:alice SET relationship = 'friend', since = 2026;

RELATE person:bob->works_at:bob_acme->company:acme;
RELATE person:carol->works_at:carol_orbit->company:orbit;
RELATE person:dave->works_at:dave_acme->company:acme;
RELATE person:heidi->works_at:heidi_orbit->company:orbit;
RELATE person:harper->works_at:harper_acme->company:acme;
RELATE person:ivan->works_at:ivan_acme->company:acme;
RELATE person:judy->works_at:judy_orbit->company:orbit;
RELATE company:acme->located_in:acme_beijing->city:beijing;
RELATE company:orbit->located_in:orbit_shanghai->city:shanghai;

COMMIT TRANSACTION;
