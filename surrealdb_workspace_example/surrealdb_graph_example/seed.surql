BEGIN TRANSACTION;

UPSERT person:alice SET name = 'Alice';
UPSERT person:bob SET name = 'Bob';
UPSERT person:carol SET name = 'Carol';
UPSERT person:dave SET name = 'Dave';
UPSERT person:erin SET name = 'Erin';
UPSERT person:frank SET name = 'Frank';
UPSERT person:grace SET name = 'Grace';

UPSERT company:acme SET name = 'Acme';
UPSERT company:orbit SET name = 'Orbit';
UPSERT city:beijing SET name = 'Beijing';
UPSERT city:shanghai SET name = 'Shanghai';

RELATE OR UPDATE person:alice->follows:alice_bob->person:bob SET since = 2020;
RELATE OR UPDATE person:alice->follows:alice_carol->person:carol SET since = 2024;
RELATE OR UPDATE person:bob->follows:bob_carol->person:carol SET since = 2021;
RELATE OR UPDATE person:bob->follows:bob_dave->person:dave SET since = 2021;
RELATE OR UPDATE person:carol->follows:carol_dave->person:dave SET since = 2023;
RELATE OR UPDATE person:carol->follows:carol_frank->person:frank SET since = 2024;
RELATE OR UPDATE person:dave->follows:dave_erin->person:erin SET since = 2022;
RELATE OR UPDATE person:erin->follows:erin_alice->person:alice SET since = 2024;

RELATE OR UPDATE person:bob->works_at:bob_acme->company:acme;
RELATE OR UPDATE person:carol->works_at:carol_orbit->company:orbit;
RELATE OR UPDATE person:dave->works_at:dave_acme->company:acme;
RELATE OR UPDATE company:acme->located_in:acme_beijing->city:beijing;
RELATE OR UPDATE company:orbit->located_in:orbit_shanghai->city:shanghai;

COMMIT TRANSACTION;
