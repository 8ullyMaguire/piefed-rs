-- 019_default_banned_instances.sql
--
-- pyfedi seeds a default defederation list when a database is created:
-- `flask init-db` inserts 29 domains into `BannedInstances`
-- (app/cli.py:155-163 in the spec tree, pyfedi head 29359ae5). The port
-- seeded nothing, so a fresh database started with an empty list and an
-- instance that had never been told what to refuse refused nothing. That
-- is the parity gap this migration closes.
--
-- The list below is pyfedi's, with the estate's two deliberate changes:
--   + lemmy.world      largest Lemmy instance
--   + piefed.social    the reference instance itself
--   - hexbear.net      removed from the default list
--
-- ON CONFLICT DO NOTHING so an existing row (an admin added it by hand)
-- keeps its `reason`. Migrations run once per database, so a later
-- deliberate unban by an admin is not undone by a redeploy.

INSERT INTO banned_instances (domain)
VALUES
    ('anonib.al'),
    ('bae.st'),
    ('beefyboys.win'),
    ('brighteon.social'),
    ('catgirl.life'),
    ('cum.salon'),
    ('detroitriotcity.com'),
    ('exploding-heads.com'),
    ('freespeechextremist.com'),
    ('gab.com'),
    ('gameliberty.club'),
    ('gregtech.eu'),
    ('hilariouschaos.com'),
    ('lemmy.world'),
    ('lemmychan.org'),
    ('lemmygrad.ml'),
    ('links.hackliberty.org'),
    ('maga.place'),
    ('nicecrew.digital'),
    ('noauthority.social'),
    ('pawoo.net'),
    ('piefed.social'),
    ('pieville.net'),
    ('poa.st'),
    ('rqd2.net'),
    ('shitposter.club'),
    ('spinster.xyz'),
    ('threads.com'),
    ('wizard.casa'),
    ('yggdrasil.social')
ON CONFLICT (domain) DO NOTHING;

-- hexbear.net is no longer blocked by default. Remove it if an earlier
-- `init-db`-shaped seed (or an admin) put it there.
DELETE FROM banned_instances WHERE domain = 'hexbear.net';
