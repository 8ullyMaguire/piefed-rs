-- Complete PieFed schema matching Python v1.7.0 models (80+ tables)
-- =====================================================================
-- Rust (Axum + SQLx) port of PieFed (Flask + SQLAlchemy)
-- Generated for PostgreSQL 15+
--
-- Key design decisions:
--   BIGSERIAL for primary keys (matches Python Integer PKs)
--   TIMESTAMPTZ for all datetime columns
--   Composite primary keys for junction/association tables
--   GIN indexes for full-text search (tsvector) and arrays
--   pg_trgm for trigram-based fuzzy search
--   Partial indexes for hot-path queries
-- =====================================================================

-- Extensions
CREATE EXTENSION IF NOT EXISTS pg_trgm;
CREATE EXTENSION IF NOT EXISTS pgcrypto;

-- =====================================================================
-- Phase 1: Base tables (no FK dependencies)
-- =====================================================================

-- 1. instance — Federated instance tracking
CREATE TABLE instance (
    id                      BIGSERIAL PRIMARY KEY,
    domain                  TEXT UNIQUE NOT NULL,
    inbox                   TEXT,
    shared_inbox            TEXT,
    outbox                  TEXT,
    software                TEXT,
    version                 TEXT,
    created_at              TIMESTAMPTZ DEFAULT NOW(),
    updated_at              TIMESTAMPTZ DEFAULT NOW(),
    last_seen               TIMESTAMPTZ,
    last_successful_send    TIMESTAMPTZ,
    failures                INTEGER DEFAULT 0,
    most_recent_attempt     TIMESTAMPTZ,
    dormant                 BOOLEAN DEFAULT FALSE,
    start_trying_again      TIMESTAMPTZ,
    gone_forever            BOOLEAN DEFAULT FALSE,
    ip_address              TEXT,
    trusted                 BOOLEAN DEFAULT FALSE,
    silenced                BOOLEAN DEFAULT FALSE,
    posting_warning         BOOLEAN DEFAULT FALSE,
    nodeinfo_href           TEXT,
    admin_note              TEXT,
    popular                 BOOLEAN DEFAULT FALSE
);

-- 2. tag — Post tags/labels
CREATE TABLE tag (
    id                      BIGSERIAL PRIMARY KEY,
    name                    TEXT UNIQUE NOT NULL,
    ap_id                   TEXT,
    created_at              TIMESTAMPTZ DEFAULT NOW()
);

-- 3. licence — Content licences
CREATE TABLE licence (
    id                      BIGSERIAL PRIMARY KEY,
    name                    TEXT,
    description             TEXT
);

-- 4. language — Supported languages
CREATE TABLE language (
    id                      BIGSERIAL PRIMARY KEY,
    code                    TEXT UNIQUE NOT NULL,
    name                    TEXT
);

-- 5. domain — External domains for post URLs
CREATE TABLE domain (
    id                      BIGSERIAL PRIMARY KEY,
    name                    TEXT UNIQUE NOT NULL,
    description             TEXT,
    posts_count             INTEGER DEFAULT 0,
    created_at              TIMESTAMPTZ DEFAULT NOW()
);

-- 6. role — User roles for RBAC
CREATE TABLE role (
    id                      BIGSERIAL PRIMARY KEY,
    name                    TEXT,
    description             TEXT
);

-- 7. cms_page — CMS/static pages (must precede settings for FK)
CREATE TABLE cms_page (
    id                      BIGSERIAL PRIMARY KEY,
    slug                    TEXT UNIQUE NOT NULL,
    title                   TEXT,
    body                    TEXT,
    body_html               TEXT,
    created_at              TIMESTAMPTZ DEFAULT NOW(),
    updated_at              TIMESTAMPTZ DEFAULT NOW()
);

-- 8. settings — Site-wide settings (singleton row)
CREATE TABLE settings (
    id                      BIGSERIAL PRIMARY KEY,
    site_name               TEXT,
    site_description        TEXT,
    site_css                TEXT,
    site_js                 TEXT,
    default_theme           TEXT,
    default_language_id     BIGINT REFERENCES language(id) ON DELETE SET NULL,
    default_sort            TEXT,
    default_comment_sort    TEXT,
    logo_id                 BIGINT,
    icon_id                 BIGINT,
    email_verification      BOOLEAN DEFAULT FALSE,
    registration_mode       TEXT DEFAULT 'open',
    email_footer_text       TEXT,
    legal_page_id           BIGINT REFERENCES cms_page(id) ON DELETE SET NULL,
    application_question    TEXT,
    captcha_enabled         BOOLEAN DEFAULT FALSE,
    totp_enabled            BOOLEAN DEFAULT FALSE,
    allowlist_mode          BOOLEAN DEFAULT FALSE,
    fediverse_reachable     BOOLEAN DEFAULT TRUE,
    private_instance        BOOLEAN DEFAULT FALSE,
    show_popular            BOOLEAN DEFAULT TRUE,
    show_all                BOOLEAN DEFAULT FALSE,
    updated_at              TIMESTAMPTZ DEFAULT NOW()
);

-- 9. site — Site metadata (legacy/multi-site)
CREATE TABLE site (
    id                      BIGSERIAL PRIMARY KEY,
    name                    TEXT,
    description             TEXT,
    theme                   TEXT,
    css                     TEXT,
    js                      TEXT,
    footer                  TEXT,
    keywords                TEXT,
    created_at              TIMESTAMPTZ DEFAULT NOW(),
    updated_at              TIMESTAMPTZ DEFAULT NOW()
);

-- 10. topic — Community topics/categories
CREATE TABLE topic (
    id                      BIGSERIAL PRIMARY KEY,
    name                    TEXT UNIQUE NOT NULL,
    slug                    TEXT UNIQUE NOT NULL,
    description             TEXT,
    image_id                BIGINT,
    community_count         INTEGER DEFAULT 0,
    post_count              INTEGER DEFAULT 0,
    created_at              TIMESTAMPTZ DEFAULT NOW(),
    ap_id                   TEXT
);

-- 11. interest — User interest categories (self-referencing)
CREATE TABLE interest (
    id                      BIGSERIAL PRIMARY KEY,
    name                    TEXT,
    slug                    TEXT,
    description             TEXT,
    parent_id               BIGINT REFERENCES interest(id) ON DELETE SET NULL,
    sort                    INTEGER DEFAULT 0,
    created_at              TIMESTAMPTZ DEFAULT NOW()
);

-- 12. emoji — Custom emoji
CREATE TABLE emoji (
    id                      BIGSERIAL PRIMARY KEY,
    name                    TEXT UNIQUE NOT NULL,
    image_url               TEXT,
    category                TEXT,
    shortcut                TEXT,
    created_at              TIMESTAMPTZ DEFAULT NOW()
);

-- 13. blocked_image — Blocked image URLs
CREATE TABLE blocked_image (
    id                      BIGSERIAL PRIMARY KEY,
    image_url               TEXT,
    reason                  TEXT,
    created_at              TIMESTAMPTZ DEFAULT NOW(),
    updated_at              TIMESTAMPTZ DEFAULT NOW(),
    purge_posts             BOOLEAN DEFAULT FALSE,
    purge_comments          BOOLEAN DEFAULT FALSE,
    purge_on_import         BOOLEAN DEFAULT FALSE
);

-- 14. instance_chooser — Instance chooser/portal entries
CREATE TABLE instance_chooser (
    id                      BIGSERIAL PRIMARY KEY,
    name                    TEXT,
    slug                    TEXT,
    description             TEXT,
    url                     TEXT,
    created_at              TIMESTAMPTZ DEFAULT NOW()
);

-- 15. cron_job_log — Cron job execution log
CREATE TABLE cron_job_log (
    id                      BIGSERIAL PRIMARY KEY,
    job_name                TEXT,
    started_at              TIMESTAMPTZ,
    completed_at            TIMESTAMPTZ,
    status                  TEXT,
    details                 TEXT
);

-- 16. activity_batch — Outgoing ActivityPub batch grouping
CREATE TABLE activity_batch (
    id                      BIGSERIAL PRIMARY KEY,
    instance_id             BIGINT REFERENCES instance(id) ON DELETE SET NULL,
    batch_type              TEXT,
    created_at              TIMESTAMPTZ DEFAULT NOW()
);

-- =====================================================================
-- Phase 2: Tables depending on Phase 1
-- =====================================================================

-- 17. instance_role — Instance admin/moderator roles
CREATE TABLE instance_role (
    instance_id             BIGINT NOT NULL REFERENCES instance(id) ON DELETE CASCADE,
    user_id                 BIGINT NOT NULL,
    role                    TEXT DEFAULT 'admin',
    PRIMARY KEY (instance_id, user_id)
);

-- 18. instance_block — User blocks of instances
CREATE TABLE instance_block (
    user_id                 BIGINT NOT NULL,
    instance_id             BIGINT NOT NULL REFERENCES instance(id) ON DELETE CASCADE,
    created_at              TIMESTAMPTZ DEFAULT NOW(),
    PRIMARY KEY (user_id, instance_id)
);

-- 19. instance_ban — Instance-level user bans
CREATE TABLE instance_ban (
    user_id                 BIGINT NOT NULL,
    instance_id             BIGINT NOT NULL REFERENCES instance(id) ON DELETE CASCADE,
    banned_until            TIMESTAMPTZ,
    PRIMARY KEY (user_id, instance_id)
);

-- 20. conversation — Private message conversations
CREATE TABLE conversation (
    id                      BIGSERIAL PRIMARY KEY,
    user_id                 BIGINT,
    reported                BOOLEAN DEFAULT FALSE,
    read                    BOOLEAN DEFAULT FALSE,
    created_at              TIMESTAMPTZ DEFAULT NOW(),
    updated_at              TIMESTAMPTZ DEFAULT NOW()
);

-- 21. chat_message — Private messages
CREATE TABLE chat_message (
    id                      BIGSERIAL PRIMARY KEY,
    conversation_id         BIGINT NOT NULL REFERENCES conversation(id) ON DELETE CASCADE,
    user_id                 BIGINT,
    body                    TEXT,
    created_at              TIMESTAMPTZ DEFAULT NOW(),
    read                    BOOLEAN DEFAULT FALSE,
    ap_id                   TEXT
);

-- 22. conversation_member — Conversation participants
CREATE TABLE conversation_member (
    conversation_id         BIGINT NOT NULL REFERENCES conversation(id) ON DELETE CASCADE,
    user_id                 BIGINT NOT NULL,
    PRIMARY KEY (conversation_id, user_id)
);

-- 23. community_flair — Community flair labels
CREATE TABLE community_flair (
    id                      BIGSERIAL PRIMARY KEY,
    community_id            BIGINT,
    name                    TEXT,
    icon                    TEXT,
    colour                  TEXT,
    ap_id                   TEXT,
    created_at              TIMESTAMPTZ DEFAULT NOW()
);

-- 24. community_flair_block — User blocks of community flairs
CREATE TABLE community_flair_block (
    id                      BIGSERIAL PRIMARY KEY,
    user_id                 BIGINT,
    flair_id                BIGINT REFERENCES community_flair(id) ON DELETE CASCADE,
    created_at              TIMESTAMPTZ DEFAULT NOW()
);

-- 25. role_permission — Permissions assigned to roles
CREATE TABLE role_permission (
    role_id                 BIGINT NOT NULL REFERENCES role(id) ON DELETE CASCADE,
    permission              TEXT NOT NULL,
    PRIMARY KEY (role_id, permission)
);

-- 26. user_registration — Pending user registrations
CREATE TABLE user_registration (
    id                      BIGSERIAL PRIMARY KEY,
    user_name               TEXT,
    email                   TEXT,
    verification_token      TEXT,
    created_at              TIMESTAMPTZ DEFAULT NOW(),
    registration_reason     TEXT,
    approved_by_id          BIGINT,
    approved                BOOLEAN DEFAULT FALSE,
    approved_at             TIMESTAMPTZ
);

-- 27. send_queue — Outgoing ActivityPub send queue
CREATE TABLE send_queue (
    id                      BIGSERIAL PRIMARY KEY,
    instance_id             BIGINT REFERENCES instance(id) ON DELETE SET NULL,
    activity_id             BIGINT,
    payload                 JSONB,
    created_at              TIMESTAMPTZ DEFAULT NOW(),
    sent                    BOOLEAN DEFAULT FALSE,
    batch_id                BIGINT REFERENCES activity_batch(id) ON DELETE SET NULL
);

-- ap_key — per-actor ActivityPub signing keypairs (RSA-2048)
CREATE TABLE ap_key (
    actor_url               TEXT PRIMARY KEY,
    private_key             TEXT NOT NULL,
    public_key              TEXT NOT NULL,
    created_at              TIMESTAMPTZ DEFAULT NOW()
);

-- =====================================================================
-- Phase 3: File table (needed before user/community)
-- =====================================================================

-- 28. file — Uploaded files/media
CREATE TABLE file (
    id                      BIGSERIAL PRIMARY KEY,
    user_id                 BIGINT,
    path                    TEXT,
    size                    BIGINT,
    media_type              TEXT,
    created_at              TIMESTAMPTZ DEFAULT NOW(),
    width                   INTEGER,
    height                  INTEGER,
    avatar_for_user         BIGINT,
    cover_for_user          BIGINT,
    community_id            BIGINT,
    post_id                 BIGINT,
    thumbnail_path          TEXT
);

-- =====================================================================
-- Phase 4: User table
-- =====================================================================

-- 29. user — Platform users
CREATE TABLE "user" (
    id                          BIGSERIAL PRIMARY KEY,
    user_name                   TEXT NOT NULL UNIQUE,
    alt_user_name               TEXT,
    title                       TEXT,
    email                       TEXT UNIQUE,
    password_hash               TEXT,
    verified                    BOOLEAN DEFAULT FALSE,
    verification_token          TEXT,
    banned                      BOOLEAN DEFAULT FALSE,
    banned_until                TIMESTAMPTZ,
    ban_posts                   BOOLEAN DEFAULT FALSE,
    ban_comments                BOOLEAN DEFAULT FALSE,
    deleted                     BOOLEAN DEFAULT FALSE,
    deleted_by                  BIGINT,
    about                       TEXT,
    about_html                  TEXT,
    keywords                    TEXT,
    matrix_user_id              TEXT,
    hide_nsfw                   BOOLEAN DEFAULT FALSE,
    hide_nsfl                   BOOLEAN DEFAULT FALSE,
    hide_gen_ai                 BOOLEAN DEFAULT FALSE,
    created                     TIMESTAMPTZ DEFAULT NOW(),
    last_seen                   TIMESTAMPTZ,
    avatar_id                   BIGINT REFERENCES file(id) ON DELETE SET NULL,
    cover_id                    BIGINT REFERENCES file(id) ON DELETE SET NULL,
    public_key                  TEXT,
    private_key                 TEXT,
    newsletter                  BOOLEAN DEFAULT FALSE,
    email_unread                BOOLEAN DEFAULT FALSE,
    email_unread_sent           BOOLEAN DEFAULT FALSE,
    receive_message_mode        TEXT DEFAULT 'anyone',
    bounces                     INTEGER DEFAULT 0,
    timezone                    TEXT,
    reputation                  REAL DEFAULT 0.0,
    attitude                    REAL DEFAULT 0.0,
    post_count                  INTEGER DEFAULT 0,
    post_reply_count            INTEGER DEFAULT 0,
    stripe_customer_id          TEXT,
    stripe_subscription_id      TEXT,
    searchable                  BOOLEAN DEFAULT TRUE,
    indexable                   BOOLEAN DEFAULT TRUE,
    bot                         BOOLEAN DEFAULT FALSE,
    bot_override                BOOLEAN DEFAULT FALSE,
    suppress_crossposts         BOOLEAN DEFAULT FALSE,
    vote_privately              BOOLEAN DEFAULT FALSE,
    can_send_pm                 BOOLEAN DEFAULT TRUE,
    finished_onboarding         BOOLEAN DEFAULT FALSE,
    ignore_bots                 BOOLEAN DEFAULT FALSE,
    unread_notifications        INTEGER DEFAULT 0,
    ip_address                  TEXT,
    ip_address_country          TEXT,
    instance_id                 BIGINT REFERENCES instance(id) ON DELETE SET NULL,
    reports                     INTEGER DEFAULT 0,
    default_sort                TEXT,
    default_comment_sort        TEXT,
    default_filter              TEXT,
    theme                       TEXT,
    font                        TEXT,
    allow_community_themes      BOOLEAN DEFAULT FALSE,
    community_keyword_filter    TEXT,
    referrer                    TEXT,
    markdown_editor             BOOLEAN DEFAULT TRUE,
    interface_language          TEXT,
    language_id                 BIGINT REFERENCES language(id) ON DELETE SET NULL,
    read_language_ids           INTEGER[] DEFAULT '{}',
    reply_collapse_threshold    INTEGER DEFAULT 0,
    reply_hide_threshold        INTEGER DEFAULT 0,
    feed_auto_follow            BOOLEAN DEFAULT FALSE,
    feed_auto_leave             BOOLEAN DEFAULT FALSE,
    accept_private_messages     TEXT DEFAULT 'anyone',
    google_oauth_id             TEXT UNIQUE,
    hide_low_quality            BOOLEAN DEFAULT FALSE,
    show_subscribed_communities BOOLEAN DEFAULT FALSE,
    additional_css              TEXT,
    mastodon_oauth_id           TEXT UNIQUE,
    discord_oauth_id            TEXT UNIQUE,
    password_updated_at         TIMESTAMPTZ,
    code_style                  TEXT,
    admin_note                  TEXT,
    page_length                 INTEGER DEFAULT 25,
    num_following               INTEGER DEFAULT 0,
    num_followers               INTEGER DEFAULT 0,
    rss_token                   TEXT,
    hide_read_posts             BOOLEAN DEFAULT FALSE,
    ap_id                       TEXT,
    ap_profile_id               TEXT UNIQUE,
    ap_public_url               TEXT,
    ap_fetched_at               TIMESTAMPTZ,
    ap_followers_url            TEXT,
    ap_preferred_username       TEXT,
    ap_manually_approves_followers BOOLEAN DEFAULT FALSE,
    ap_deleted_at               TIMESTAMPTZ,
    ap_inbox_url                TEXT,
    ap_domain                   TEXT,
    search_vector               TSVECTOR
);

-- Now that user exists, add circular FKs
ALTER TABLE instance_role ADD CONSTRAINT fk_instance_role_user_id
    FOREIGN KEY (user_id) REFERENCES "user"(id) ON DELETE CASCADE;
ALTER TABLE instance_block ADD CONSTRAINT fk_instance_block_user_id
    FOREIGN KEY (user_id) REFERENCES "user"(id) ON DELETE CASCADE;
ALTER TABLE instance_ban ADD CONSTRAINT fk_instance_ban_user_id
    FOREIGN KEY (user_id) REFERENCES "user"(id) ON DELETE CASCADE;
ALTER TABLE conversation ADD CONSTRAINT fk_conversation_user_id
    FOREIGN KEY (user_id) REFERENCES "user"(id) ON DELETE SET NULL;
ALTER TABLE chat_message ADD CONSTRAINT fk_chat_message_user_id
    FOREIGN KEY (user_id) REFERENCES "user"(id) ON DELETE SET NULL;
ALTER TABLE conversation_member ADD CONSTRAINT fk_conversation_member_user_id
    FOREIGN KEY (user_id) REFERENCES "user"(id) ON DELETE CASCADE;
ALTER TABLE community_flair_block ADD CONSTRAINT fk_community_flair_block_user_id
    FOREIGN KEY (user_id) REFERENCES "user"(id) ON DELETE CASCADE;
ALTER TABLE user_registration ADD CONSTRAINT fk_user_registration_approved_by_id
    FOREIGN KEY (approved_by_id) REFERENCES "user"(id) ON DELETE SET NULL;
ALTER TABLE file ADD CONSTRAINT fk_file_user_id
    FOREIGN KEY (user_id) REFERENCES "user"(id) ON DELETE SET NULL;
ALTER TABLE file ADD CONSTRAINT fk_file_avatar_for_user
    FOREIGN KEY (avatar_for_user) REFERENCES "user"(id) ON DELETE SET NULL;
ALTER TABLE file ADD CONSTRAINT fk_file_cover_for_user
    FOREIGN KEY (cover_for_user) REFERENCES "user"(id) ON DELETE SET NULL;

-- =====================================================================
-- Phase 5: Community table
-- =====================================================================

-- 30. community — Communities (subreddit equivalents)
CREATE TABLE community (
    id                          BIGSERIAL PRIMARY KEY,
    icon_id                     BIGINT REFERENCES file(id) ON DELETE SET NULL,
    image_id                    BIGINT REFERENCES file(id) ON DELETE SET NULL,
    user_id                     BIGINT REFERENCES "user"(id) ON DELETE SET NULL,
    name                        TEXT UNIQUE NOT NULL,
    title                       TEXT,
    description                 TEXT,
    description_html            TEXT,
    theme                       TEXT,
    rules                       TEXT,
    content_warning             TEXT,
    subscriptions_count         INTEGER DEFAULT 0,
    total_subscriptions_count   INTEGER DEFAULT 0,
    post_count                  INTEGER DEFAULT 0,
    post_reply_count            INTEGER DEFAULT 0,
    nsfw                        BOOLEAN DEFAULT FALSE,
    nsfl                        BOOLEAN DEFAULT FALSE,
    ai_generated                BOOLEAN DEFAULT FALSE,
    instance_id                 BIGINT REFERENCES instance(id) ON DELETE SET NULL,
    low_quality                 BOOLEAN DEFAULT FALSE,
    created_at                  TIMESTAMPTZ DEFAULT NOW(),
    last_active                 TIMESTAMPTZ,
    public_key                  TEXT,
    private_key                 TEXT,
    content_retention            TEXT,
    topic_id                    BIGINT REFERENCES topic(id) ON DELETE SET NULL,
    default_layout              TEXT,
    default_post_type           TEXT DEFAULT 'link',
    posting_warning             BOOLEAN DEFAULT FALSE,
    downvote_accept_mode        TEXT DEFAULT 'anyone',
    rss_url                     TEXT,
    can_be_archived             BOOLEAN DEFAULT FALSE,
    always_translate            BOOLEAN DEFAULT FALSE,
    post_url_type               TEXT DEFAULT 'any',
    question_answer             BOOLEAN DEFAULT FALSE,
    first_federated_at          TIMESTAMPTZ,
    ap_id                       TEXT,
    ap_profile_id               TEXT UNIQUE,
    ap_followers_url            TEXT,
    ap_preferred_username       TEXT,
    ap_discoverable             BOOLEAN DEFAULT TRUE,
    ap_public_url               TEXT,
    ap_fetched_at               TIMESTAMPTZ,
    ap_deleted_at               TIMESTAMPTZ,
    ap_inbox_url                TEXT,
    ap_outbox_url               TEXT,
    ap_featured_url             TEXT,
    ap_moderators_url           TEXT,
    ap_domain                   TEXT,
    banned                      BOOLEAN DEFAULT FALSE,
    restricted_to_mods          BOOLEAN DEFAULT FALSE,
    local_only                  BOOLEAN DEFAULT FALSE,
    private                     BOOLEAN DEFAULT FALSE,
    encrypted                   BOOLEAN DEFAULT FALSE,
    invitations                 BOOLEAN DEFAULT FALSE,
    new_mods_wanted             BOOLEAN DEFAULT FALSE,
    searchable                  BOOLEAN DEFAULT TRUE,
    private_mods                BOOLEAN DEFAULT FALSE,
    un_moderated                BOOLEAN DEFAULT FALSE,
    active_daily                INTEGER DEFAULT 0,
    active_weekly               INTEGER DEFAULT 0,
    active_monthly              INTEGER DEFAULT 0,
    active_6monthly             INTEGER DEFAULT 0,
    show_popular                BOOLEAN DEFAULT TRUE,
    show_all                    BOOLEAN DEFAULT FALSE,
    ignore_remote_language      BOOLEAN DEFAULT FALSE,
    ignore_remote_gen_ai        BOOLEAN DEFAULT FALSE,
    search_vector               TSVECTOR
);

-- Fix file FKs that reference community
ALTER TABLE file ADD CONSTRAINT fk_file_community_id
    FOREIGN KEY (community_id) REFERENCES community(id) ON DELETE SET NULL;

-- Fix community_flair FK now that community exists
ALTER TABLE community_flair DROP CONSTRAINT IF EXISTS fk_community_flair_community_id;
ALTER TABLE community_flair ADD CONSTRAINT fk_community_flair_community_id
    FOREIGN KEY (community_id) REFERENCES community(id) ON DELETE SET NULL;

-- =====================================================================
-- Phase 6: Tables depending on user/community
-- =====================================================================

-- 31. passkey — WebAuthn passkeys
CREATE TABLE passkey (
    id                      BIGSERIAL PRIMARY KEY,
    user_id                 BIGINT NOT NULL REFERENCES "user"(id) ON DELETE CASCADE,
    credential_id           TEXT UNIQUE NOT NULL,
    public_key              TEXT,
    sign_count              BIGINT DEFAULT 0,
    created_at              TIMESTAMPTZ DEFAULT NOW(),
    last_used               TIMESTAMPTZ,
    friendly_name           TEXT
);

-- 32. activity_log — User activity audit log
CREATE TABLE activity_log (
    id                      BIGSERIAL PRIMARY KEY,
    user_id                 BIGINT REFERENCES "user"(id) ON DELETE SET NULL,
    action                  TEXT,
    target_type             TEXT,
    target_id               BIGINT,
    details                 TEXT,
    created_at              TIMESTAMPTZ DEFAULT NOW()
);

-- 33. community_invitation — Community invitation tokens
CREATE TABLE community_invitation (
    id                      BIGSERIAL PRIMARY KEY,
    community_id            BIGINT REFERENCES community(id) ON DELETE CASCADE,
    user_id                 BIGINT REFERENCES "user"(id) ON DELETE CASCADE,
    token                   TEXT,
    invited_by              BIGINT REFERENCES "user"(id) ON DELETE SET NULL,
    created_at              TIMESTAMPTZ DEFAULT NOW(),
    accepted_at             TIMESTAMPTZ
);

-- 34. community_theme_allowed — Users allowed to set community themes
CREATE TABLE community_theme_allowed (
    id                      BIGSERIAL PRIMARY KEY,
    community_id            BIGINT REFERENCES community(id) ON DELETE CASCADE,
    user_id                 BIGINT REFERENCES "user"(id) ON DELETE CASCADE,
    created_at              TIMESTAMPTZ DEFAULT NOW()
);

-- 35. community_block — User blocks of communities
CREATE TABLE community_block (
    user_id                 BIGINT NOT NULL REFERENCES "user"(id) ON DELETE CASCADE,
    community_id            BIGINT NOT NULL REFERENCES community(id) ON DELETE CASCADE,
    created_at              TIMESTAMPTZ DEFAULT NOW(),
    PRIMARY KEY (user_id, community_id)
);

-- 36. community_member — Community membership
CREATE TABLE community_member (
    user_id                 BIGINT NOT NULL REFERENCES "user"(id) ON DELETE CASCADE,
    community_id            BIGINT NOT NULL REFERENCES community(id) ON DELETE CASCADE,
    role                    INTEGER DEFAULT 1,
    joined                  TIMESTAMPTZ DEFAULT NOW(),
    notifications           BOOLEAN DEFAULT FALSE,
    favourites_count        INTEGER DEFAULT 0,
    PRIMARY KEY (user_id, community_id)
);

-- 37. community_favourite — User's favourited communities
CREATE TABLE community_favourite (
    user_id                 BIGINT NOT NULL REFERENCES "user"(id) ON DELETE CASCADE,
    community_id            BIGINT NOT NULL REFERENCES community(id) ON DELETE CASCADE,
    PRIMARY KEY (user_id, community_id)
);

-- 38. community_wiki_page — Community wiki pages
CREATE TABLE community_wiki_page (
    id                      BIGSERIAL PRIMARY KEY,
    community_id            BIGINT REFERENCES community(id) ON DELETE CASCADE,
    user_id                 BIGINT REFERENCES "user"(id) ON DELETE SET NULL,
    title                   TEXT,
    slug                    TEXT,
    body                    TEXT,
    body_html               TEXT,
    created_at              TIMESTAMPTZ DEFAULT NOW(),
    updated_at              TIMESTAMPTZ DEFAULT NOW(),
    revisions_count         INTEGER DEFAULT 0
);

-- 39. community_wiki_page_revision — Wiki page edit history
CREATE TABLE community_wiki_page_revision (
    id                      BIGSERIAL PRIMARY KEY,
    page_id                 BIGINT NOT NULL REFERENCES community_wiki_page(id) ON DELETE CASCADE,
    user_id                 BIGINT REFERENCES "user"(id) ON DELETE SET NULL,
    title                   TEXT,
    slug                    TEXT,
    body                    TEXT,
    body_html               TEXT,
    created_at              TIMESTAMPTZ DEFAULT NOW()
);

-- 40. user_follower — User follow relationships
CREATE TABLE user_follower (
    user_id                 BIGINT NOT NULL REFERENCES "user"(id) ON DELETE CASCADE,
    follower_id             BIGINT NOT NULL REFERENCES "user"(id) ON DELETE CASCADE,
    approved                BOOLEAN DEFAULT FALSE,
    created_at              TIMESTAMPTZ DEFAULT NOW(),
    notifications           BOOLEAN DEFAULT FALSE,
    PRIMARY KEY (user_id, follower_id)
);

-- 41. community_ban — Community-level user bans
CREATE TABLE community_ban (
    user_id                 BIGINT NOT NULL REFERENCES "user"(id) ON DELETE CASCADE,
    community_id            BIGINT NOT NULL REFERENCES community(id) ON DELETE CASCADE,
    banned_until            TIMESTAMPTZ,
    initiator_id            BIGINT REFERENCES "user"(id) ON DELETE SET NULL,
    reason                  TEXT,
    created_at              TIMESTAMPTZ DEFAULT NOW(),
    PRIMARY KEY (user_id, community_id)
);

-- 42. user_note — Moderator notes about users
CREATE TABLE user_note (
    id                      BIGSERIAL PRIMARY KEY,
    user_id                 BIGINT REFERENCES "user"(id) ON DELETE CASCADE,
    target_id               BIGINT REFERENCES "user"(id) ON DELETE CASCADE,
    note                    TEXT,
    created_at              TIMESTAMPTZ DEFAULT NOW(),
    updated_at              TIMESTAMPTZ DEFAULT NOW()
);

-- 43. user_extra_field — User profile extra fields
CREATE TABLE user_extra_field (
    id                      BIGSERIAL PRIMARY KEY,
    user_id                 BIGINT NOT NULL REFERENCES "user"(id) ON DELETE CASCADE,
    label                   TEXT,
    value                   TEXT,
    ordering                INTEGER DEFAULT 0
);

-- 44. user_block — User-to-user blocks
CREATE TABLE user_block (
    user_id                 BIGINT NOT NULL REFERENCES "user"(id) ON DELETE CASCADE,
    blocked_id              BIGINT NOT NULL REFERENCES "user"(id) ON DELETE CASCADE,
    created_at              TIMESTAMPTZ DEFAULT NOW(),
    PRIMARY KEY (user_id, blocked_id)
);

-- 45. user_role — User-to-role assignments
CREATE TABLE user_role (
    user_id                 BIGINT NOT NULL REFERENCES "user"(id) ON DELETE CASCADE,
    role_id                 BIGINT NOT NULL REFERENCES role(id) ON DELETE CASCADE,
    PRIMARY KEY (user_id, role_id)
);

-- 46. community_join_request — Pending community join requests
CREATE TABLE community_join_request (
    id                      BIGSERIAL PRIMARY KEY,
    user_id                 BIGINT NOT NULL REFERENCES "user"(id) ON DELETE CASCADE,
    community_id            BIGINT NOT NULL REFERENCES community(id) ON DELETE CASCADE,
    message                 TEXT,
    created_at              TIMESTAMPTZ DEFAULT NOW(),
    processed               BOOLEAN DEFAULT FALSE,
    accepted                BOOLEAN DEFAULT FALSE
);

-- 47. user_follow_request — Pending user follow requests
CREATE TABLE user_follow_request (
    id                      BIGSERIAL PRIMARY KEY,
    user_id                 BIGINT NOT NULL REFERENCES "user"(id) ON DELETE CASCADE,
    target_id               BIGINT NOT NULL REFERENCES "user"(id) ON DELETE CASCADE,
    message                 TEXT,
    created_at              TIMESTAMPTZ DEFAULT NOW(),
    processed               BOOLEAN DEFAULT FALSE,
    accepted                BOOLEAN DEFAULT FALSE
);

-- 48. domain_block — User blocks of external domains
CREATE TABLE domain_block (
    id                      BIGSERIAL PRIMARY KEY,
    domain_id               BIGINT REFERENCES domain(id) ON DELETE CASCADE,
    user_id                 BIGINT REFERENCES "user"(id) ON DELETE CASCADE,
    created_at              TIMESTAMPTZ DEFAULT NOW()
);

-- 49. community_language — Languages allowed in a community
CREATE TABLE community_language (
    community_id            BIGINT NOT NULL REFERENCES community(id) ON DELETE CASCADE,
    language_id             BIGINT NOT NULL REFERENCES language(id) ON DELETE CASCADE,
    PRIMARY KEY (community_id, language_id)
);

-- 50. user_flair — User-assigned flairs
CREATE TABLE user_flair (
    id                      BIGSERIAL PRIMARY KEY,
    user_id                 BIGINT NOT NULL REFERENCES "user"(id) ON DELETE CASCADE,
    community_flair_id      BIGINT NOT NULL REFERENCES community_flair(id) ON DELETE CASCADE,
    created_at              TIMESTAMPTZ DEFAULT NOW()
);

-- =====================================================================
-- Phase 7: Post and reply tables
-- =====================================================================

-- 51. post — Posts (links, text, images, polls)
CREATE TABLE post (
    id                          BIGSERIAL PRIMARY KEY,
    user_id                     BIGINT REFERENCES "user"(id) ON DELETE SET NULL,
    community_id                BIGINT REFERENCES community(id) ON DELETE SET NULL,
    image_id                    BIGINT REFERENCES file(id) ON DELETE SET NULL,
    domain_id                   BIGINT REFERENCES domain(id) ON DELETE SET NULL,
    instance_id                 BIGINT REFERENCES instance(id) ON DELETE SET NULL,
    licence_id                  BIGINT REFERENCES licence(id) ON DELETE SET NULL,
    status                      INTEGER DEFAULT 1,
    slug                        TEXT,
    title                       TEXT NOT NULL,
    url                         VARCHAR(2048),
    body                        TEXT,
    body_html                   TEXT,
    type                        TEXT DEFAULT 'link',
    microblog                   BOOLEAN DEFAULT FALSE,
    comments_enabled            BOOLEAN DEFAULT TRUE,
    deleted                     BOOLEAN DEFAULT FALSE,
    deleted_by                  BIGINT,
    mea_culpa                   BOOLEAN DEFAULT FALSE,
    has_embed                   BOOLEAN DEFAULT FALSE,
    reply_count                 INTEGER DEFAULT 0,
    reply_count_cross_posted    INTEGER DEFAULT 0,
    score                       INTEGER DEFAULT 0,
    nsfw                        BOOLEAN DEFAULT FALSE,
    nsfl                        BOOLEAN DEFAULT FALSE,
    sticky                      BOOLEAN DEFAULT FALSE,
    instance_sticky             BOOLEAN DEFAULT FALSE,
    ai_generated                BOOLEAN DEFAULT FALSE,
    notify_author               BOOLEAN DEFAULT TRUE,
    indexable                   BOOLEAN DEFAULT TRUE,
    from_bot                    BOOLEAN DEFAULT FALSE,
    private                     BOOLEAN DEFAULT FALSE,
    created_at                  TIMESTAMPTZ DEFAULT NOW(),
    posted_at                   TIMESTAMPTZ DEFAULT NOW(),
    last_active                 TIMESTAMPTZ DEFAULT NOW(),
    ip                          TEXT,
    up_votes                    INTEGER DEFAULT 0,
    down_votes                  INTEGER DEFAULT 0,
    ranking                     REAL DEFAULT 0.0,
    ranking_scaled              REAL DEFAULT 0.0,
    edited_at                   TIMESTAMPTZ,
    reports                     INTEGER DEFAULT 0,
    language_id                 BIGINT REFERENCES language(id) ON DELETE SET NULL,
    cross_posts                 INTEGER[] DEFAULT '{}',
    scheduled_for               TIMESTAMPTZ,
    repeat                      INTEGER,
    stop_repeating              BOOLEAN DEFAULT FALSE,
    emoji_reactions             JSONB DEFAULT '{}',
    post_boosts                 JSONB DEFAULT '{}',
    timezone                    TEXT,
    archived                    BOOLEAN DEFAULT FALSE,
    ap_id                       TEXT UNIQUE,
    ap_create_id                TEXT,
    ap_announce_id              TEXT,
    ap_updated                  TIMESTAMPTZ,
    search_vector               TSVECTOR
);

-- Now fix file FK to post (post table now exists)
ALTER TABLE file ADD CONSTRAINT fk_file_post_id
    FOREIGN KEY (post_id) REFERENCES post(id) ON DELETE SET NULL;

-- 52. post_reply — Comments/replies on posts
CREATE TABLE post_reply (
    id                          BIGSERIAL PRIMARY KEY,
    user_id                     BIGINT REFERENCES "user"(id) ON DELETE SET NULL,
    post_id                     BIGINT NOT NULL REFERENCES post(id) ON DELETE CASCADE,
    community_id                BIGINT REFERENCES community(id) ON DELETE SET NULL,
    domain_id                   BIGINT REFERENCES domain(id) ON DELETE SET NULL,
    image_id                    BIGINT REFERENCES file(id) ON DELETE SET NULL,
    parent_id                   BIGINT REFERENCES post_reply(id) ON DELETE CASCADE,
    root_id                     BIGINT REFERENCES post(id) ON DELETE CASCADE,
    depth                       INTEGER DEFAULT 0,
    path                        INTEGER[] DEFAULT '{}',
    child_count                 INTEGER DEFAULT 0,
    instance_id                 BIGINT REFERENCES instance(id) ON DELETE SET NULL,
    body                        TEXT,
    body_html                   TEXT,
    body_html_safe              TEXT,
    score                       INTEGER DEFAULT 0,
    indexable                   BOOLEAN DEFAULT TRUE,
    nsfw                        BOOLEAN DEFAULT FALSE,
    private                     BOOLEAN DEFAULT FALSE,
    distinguished               BOOLEAN DEFAULT FALSE,
    notify_author               BOOLEAN DEFAULT TRUE,
    created_at                  TIMESTAMPTZ DEFAULT NOW(),
    posted_at                   TIMESTAMPTZ DEFAULT NOW(),
    deleted                     BOOLEAN DEFAULT FALSE,
    deleted_by                  BIGINT,
    replies_enabled             BOOLEAN DEFAULT TRUE,
    sticky                      BOOLEAN DEFAULT FALSE,
    ip                          TEXT,
    from_bot                    BOOLEAN DEFAULT FALSE,
    up_votes                    INTEGER DEFAULT 0,
    down_votes                  INTEGER DEFAULT 0,
    ranking                     REAL DEFAULT 0.0,
    language_id                 BIGINT REFERENCES language(id) ON DELETE SET NULL,
    edited_at                   TIMESTAMPTZ,
    reports                     INTEGER DEFAULT 0,
    answer                      BOOLEAN DEFAULT FALSE,
    emoji_reactions             JSONB DEFAULT '{}',
    collapsible                 BOOLEAN DEFAULT FALSE,
    ap_id                       TEXT UNIQUE,
    ap_create_id                TEXT,
    ap_announce_id              TEXT,
    ap_updated                  TIMESTAMPTZ,
    search_vector               TSVECTOR
);

-- 53. scheduled_post — Posts scheduled for future publication
CREATE TABLE scheduled_post (
    id                      BIGSERIAL PRIMARY KEY,
    user_id                 BIGINT NOT NULL REFERENCES "user"(id) ON DELETE CASCADE,
    community_id            BIGINT REFERENCES community(id) ON DELETE SET NULL,
    title                   TEXT,
    body                    TEXT,
    url                     TEXT,
    image_id                BIGINT REFERENCES file(id) ON DELETE SET NULL,
    scheduled_for           TIMESTAMPTZ,
    repeat                  INTEGER,
    stop_repeating          BOOLEAN DEFAULT FALSE,
    posted_at               TIMESTAMPTZ,
    created_at              TIMESTAMPTZ DEFAULT NOW(),
    notify_author           BOOLEAN DEFAULT TRUE,
    type                    TEXT DEFAULT 'link',
    nsfw                    BOOLEAN DEFAULT FALSE,
    language_id             BIGINT REFERENCES language(id) ON DELETE SET NULL,
    ap_id                   TEXT
);

-- 54. post_vote — Votes on posts
CREATE TABLE post_vote (
    id                      BIGSERIAL PRIMARY KEY,
    user_id                 BIGINT NOT NULL REFERENCES "user"(id) ON DELETE CASCADE,
    post_id                 BIGINT NOT NULL REFERENCES post(id) ON DELETE CASCADE,
    value                   INTEGER NOT NULL,
    created_at              TIMESTAMPTZ DEFAULT NOW(),
    ap_id                   TEXT,
    UNIQUE (user_id, post_id)
);
ALTER TABLE post_vote ADD CONSTRAINT chk_post_vote_value CHECK (value IN (1, -1));

-- 55. post_reply_vote — Votes on replies
CREATE TABLE post_reply_vote (
    id                      BIGSERIAL PRIMARY KEY,
    user_id                 BIGINT NOT NULL REFERENCES "user"(id) ON DELETE CASCADE,
    post_reply_id           BIGINT NOT NULL REFERENCES post_reply(id) ON DELETE CASCADE,
    value                   INTEGER NOT NULL,
    created_at              TIMESTAMPTZ DEFAULT NOW(),
    ap_id                   TEXT,
    UNIQUE (user_id, post_reply_id)
);
ALTER TABLE post_reply_vote ADD CONSTRAINT chk_post_reply_vote_value CHECK (value IN (1, -1));

-- 56. post_boost — Post boosts/reblogs
CREATE TABLE post_boost (
    id                      BIGSERIAL PRIMARY KEY,
    user_id                 BIGINT NOT NULL REFERENCES "user"(id) ON DELETE CASCADE,
    post_id                 BIGINT NOT NULL REFERENCES post(id) ON DELETE CASCADE,
    created_at              TIMESTAMPTZ DEFAULT NOW(),
    ap_id                   TEXT
);

-- 57. post_tag — Post-to-tag associations
CREATE TABLE post_tag (
    post_id                 BIGINT NOT NULL REFERENCES post(id) ON DELETE CASCADE,
    tag_id                  BIGINT NOT NULL REFERENCES tag(id) ON DELETE CASCADE,
    PRIMARY KEY (post_id, tag_id)
);

-- 58. post_flair — Post-to-flair associations
CREATE TABLE post_flair (
    post_id                 BIGINT NOT NULL REFERENCES post(id) ON DELETE CASCADE,
    flair_id                BIGINT NOT NULL REFERENCES community_flair(id) ON DELETE CASCADE,
    PRIMARY KEY (post_id, flair_id)
);

-- 59. post_bookmark — Post bookmarks
CREATE TABLE post_bookmark (
    user_id                 BIGINT NOT NULL REFERENCES "user"(id) ON DELETE CASCADE,
    post_id                 BIGINT NOT NULL REFERENCES post(id) ON DELETE CASCADE,
    created_at              TIMESTAMPTZ DEFAULT NOW(),
    PRIMARY KEY (user_id, post_id)
);

-- 60. post_reply_bookmark — Reply bookmarks
CREATE TABLE post_reply_bookmark (
    user_id                 BIGINT NOT NULL REFERENCES "user"(id) ON DELETE CASCADE,
    post_reply_id           BIGINT NOT NULL REFERENCES post_reply(id) ON DELETE CASCADE,
    created_at              TIMESTAMPTZ DEFAULT NOW(),
    PRIMARY KEY (user_id, post_reply_id)
);

-- 61. post_file — Gallery images for posts
CREATE TABLE post_file (
    post_id                 BIGINT NOT NULL REFERENCES post(id) ON DELETE CASCADE,
    file_id                 BIGINT NOT NULL REFERENCES file(id) ON DELETE CASCADE,
    PRIMARY KEY (post_id, file_id)
);

-- 62. read_posts — Tracked post read status
CREATE TABLE read_posts (
    user_id                 BIGINT NOT NULL REFERENCES "user"(id) ON DELETE CASCADE,
    post_id                 BIGINT NOT NULL REFERENCES post(id) ON DELETE CASCADE,
    interacted_at           TIMESTAMPTZ DEFAULT NOW(),
    PRIMARY KEY (user_id, post_id)
);

-- 63. hidden_posts — User-hidden posts
CREATE TABLE hidden_posts (
    user_id                 BIGINT NOT NULL REFERENCES "user"(id) ON DELETE CASCADE,
    post_id                 BIGINT NOT NULL REFERENCES post(id) ON DELETE CASCADE,
    interacted_at           TIMESTAMPTZ DEFAULT NOW(),
    PRIMARY KEY (user_id, post_id)
);

-- =====================================================================
-- Phase 8: Feature tables
-- =====================================================================

-- 64. poll — Post polls
CREATE TABLE poll (
    post_id                 BIGINT PRIMARY KEY REFERENCES post(id) ON DELETE CASCADE,
    end_poll                TIMESTAMPTZ,
    mode                    INTEGER DEFAULT 0,
    local_only              BOOLEAN DEFAULT FALSE,
    latest_vote             TIMESTAMPTZ
);

-- 65. poll_choice — Poll choices/options
CREATE TABLE poll_choice (
    id                      BIGSERIAL,
    post_id                 BIGINT NOT NULL REFERENCES post(id) ON DELETE CASCADE,
    poll_id                 BIGINT REFERENCES poll(post_id) ON DELETE CASCADE,
    body                    TEXT,
    vote_count              INTEGER DEFAULT 0,
    PRIMARY KEY (id, post_id)
);

-- 66. poll_choice_vote — Individual poll votes
CREATE TABLE poll_choice_vote (
    poll_choice_id          BIGINT NOT NULL,
    user_id                 BIGINT NOT NULL REFERENCES "user"(id) ON DELETE CASCADE,
    created_at              TIMESTAMPTZ DEFAULT NOW(),
    PRIMARY KEY (poll_choice_id, user_id)
);

-- 67. event — Calendar events
CREATE TABLE event (
    id                      BIGSERIAL PRIMARY KEY,
    post_id                 BIGINT REFERENCES post(id) ON DELETE CASCADE,
    community_id            BIGINT REFERENCES community(id) ON DELETE SET NULL,
    user_id                 BIGINT REFERENCES "user"(id) ON DELETE SET NULL,
    title                   TEXT,
    body                    TEXT,
    body_html               TEXT,
    event_start             TIMESTAMPTZ,
    event_end               TIMESTAMPTZ,
    location                TEXT,
    location_url            TEXT,
    repeat                  INTEGER,
    image_id                BIGINT REFERENCES file(id) ON DELETE SET NULL,
    created_at              TIMESTAMPTZ DEFAULT NOW(),
    ap_id                   TEXT
);

-- 68. notification — User notifications
CREATE TABLE notification (
    id                      BIGSERIAL PRIMARY KEY,
    title                   TEXT,
    url                     TEXT,
    read                    BOOLEAN DEFAULT FALSE,
    user_id                 BIGINT NOT NULL REFERENCES "user"(id) ON DELETE CASCADE,
    author_id               BIGINT REFERENCES "user"(id) ON DELETE SET NULL,
    created_at              TIMESTAMPTZ DEFAULT NOW(),
    notif_type              INTEGER,
    subtype                 INTEGER,
    targets                 JSONB
);

-- 69. report — User reports
CREATE TABLE report (
    id                      BIGSERIAL PRIMARY KEY,
    reasons                 TEXT,
    description             TEXT,
    status                  INTEGER DEFAULT 0,
    type                    INTEGER,
    reporter_id             BIGINT REFERENCES "user"(id) ON DELETE SET NULL,
    suspect_community_id    BIGINT REFERENCES community(id) ON DELETE SET NULL,
    suspect_user_id         BIGINT REFERENCES "user"(id) ON DELETE SET NULL,
    suspect_post_id         BIGINT REFERENCES post(id) ON DELETE SET NULL,
    suspect_post_reply_id   BIGINT REFERENCES post_reply(id) ON DELETE SET NULL,
    suspect_conversation_id BIGINT REFERENCES conversation(id) ON DELETE SET NULL,
    in_community_id         BIGINT REFERENCES community(id) ON DELETE SET NULL,
    source_instance_id      BIGINT REFERENCES instance(id) ON DELETE SET NULL,
    created_at              TIMESTAMPTZ DEFAULT NOW(),
    updated                 TIMESTAMPTZ,
    targets                 JSONB
);

-- 70. notification_subscription — Notification subscriptions
CREATE TABLE notification_subscription (
    id                      BIGSERIAL PRIMARY KEY,
    user_id                 BIGINT NOT NULL REFERENCES "user"(id) ON DELETE CASCADE,
    community_id            BIGINT REFERENCES community(id) ON DELETE CASCADE,
    post_id                 BIGINT REFERENCES post(id) ON DELETE CASCADE,
    topic_id                BIGINT REFERENCES topic(id) ON DELETE CASCADE,
    feed_id                 BIGINT,
    notif_type              INTEGER
);

-- 71. filter — User content filters
CREATE TABLE filter (
    id                      BIGSERIAL PRIMARY KEY,
    user_id                 BIGINT NOT NULL REFERENCES "user"(id) ON DELETE CASCADE,
    name                    TEXT,
    phrase                  TEXT,
    community_id            BIGINT REFERENCES community(id) ON DELETE CASCADE,
    user_id_filtered        BIGINT REFERENCES "user"(id) ON DELETE CASCADE,
    created_at              TIMESTAMPTZ DEFAULT NOW()
);

-- 72. activity_pub_log — ActivityPub activity log
CREATE TABLE activity_pub_log (
    id                      BIGSERIAL PRIMARY KEY,
    ap_id                   TEXT,
    status                  TEXT,
    activity_type           TEXT,
    source_instance_id      BIGINT REFERENCES instance(id) ON DELETE SET NULL,
    target_instance_id      BIGINT REFERENCES instance(id) ON DELETE SET NULL,
    local                   BOOLEAN DEFAULT FALSE,
    payload                 JSONB,
    created_at              TIMESTAMPTZ DEFAULT NOW()
);

-- 73. mod_log — Moderator action log
CREATE TABLE mod_log (
    id                      BIGSERIAL PRIMARY KEY,
    action                  TEXT,
    post_id                 BIGINT REFERENCES post(id) ON DELETE SET NULL,
    post_reply_id           BIGINT REFERENCES post_reply(id) ON DELETE SET NULL,
    community_id            BIGINT REFERENCES community(id) ON DELETE SET NULL,
    user_id                 BIGINT REFERENCES "user"(id) ON DELETE SET NULL,
    target_user_id          BIGINT REFERENCES "user"(id) ON DELETE SET NULL,
    reason                  TEXT,
    created_at              TIMESTAMPTZ DEFAULT NOW(),
    via_ap                  BOOLEAN DEFAULT FALSE
);

-- 74. ip_ban — IP address bans
CREATE TABLE ip_ban (
    id                      BIGSERIAL PRIMARY KEY,
    ip_address              TEXT,
    user_id                 BIGINT REFERENCES "user"(id) ON DELETE SET NULL,
    banned_by               BIGINT REFERENCES "user"(id) ON DELETE SET NULL,
    reason                  TEXT,
    created_at              TIMESTAMPTZ DEFAULT NOW(),
    expires_at              TIMESTAMPTZ
);

-- 75. archived_post_reply — Archived/soft-deleted replies
CREATE TABLE archived_post_reply (
    id                      BIGSERIAL PRIMARY KEY,
    post_id                 BIGINT REFERENCES post(id) ON DELETE SET NULL,
    data                    JSONB,
    created_at              TIMESTAMPTZ DEFAULT NOW()
);

-- 76. reminder — User reminders
CREATE TABLE reminder (
    id                      BIGSERIAL PRIMARY KEY,
    user_id                 BIGINT NOT NULL REFERENCES "user"(id) ON DELETE CASCADE,
    post_id                 BIGINT REFERENCES post(id) ON DELETE SET NULL,
    post_reply_id           BIGINT REFERENCES post_reply(id) ON DELETE SET NULL,
    remind_at               TIMESTAMPTZ,
    sent                    BOOLEAN DEFAULT FALSE,
    created_at              TIMESTAMPTZ DEFAULT NOW()
);

-- 77. revoked_token — Revoked auth tokens
CREATE TABLE revoked_token (
    id                      BIGSERIAL PRIMARY KEY,
    token_hash              TEXT,
    user_id                 BIGINT REFERENCES "user"(id) ON DELETE SET NULL,
    revoked_at              TIMESTAMPTZ DEFAULT NOW(),
    expires_at              TIMESTAMPTZ
);

-- 78. bot_challenge — Bot detection challenges
CREATE TABLE bot_challenge (
    id                      BIGSERIAL PRIMARY KEY,
    uuid                    TEXT UNIQUE NOT NULL,
    user_id                 BIGINT REFERENCES "user"(id) ON DELETE SET NULL,
    challenge               TEXT,
    response                TEXT,
    verified                BOOLEAN DEFAULT FALSE,
    created_at              TIMESTAMPTZ DEFAULT NOW(),
    expires_at              TIMESTAMPTZ
);

-- =====================================================================
-- Phase 9: Feed system
-- =====================================================================

-- 79. feed — Curated feeds/aggregations
CREATE TABLE feed (
    id                      BIGSERIAL PRIMARY KEY,
    user_id                 BIGINT REFERENCES "user"(id) ON DELETE SET NULL,
    title                   TEXT,
    name                    TEXT,
    machine_name            TEXT,
    description             TEXT,
    description_html        TEXT,
    nsfw                    BOOLEAN DEFAULT FALSE,
    nsfl                    BOOLEAN DEFAULT FALSE,
    public_key              TEXT,
    private_key             TEXT,
    subscriptions_count     INTEGER DEFAULT 0,
    instance_id             BIGINT REFERENCES instance(id) ON DELETE SET NULL,
    icon_id                 BIGINT REFERENCES file(id) ON DELETE SET NULL,
    image_id                BIGINT REFERENCES file(id) ON DELETE SET NULL,
    num_communities         INTEGER DEFAULT 0,
    created_at              TIMESTAMPTZ DEFAULT NOW(),
    public                  BOOLEAN DEFAULT FALSE,
    last_edit               TIMESTAMPTZ,
    parent_feed_id          BIGINT REFERENCES feed(id) ON DELETE SET NULL,
    is_instance_feed        BOOLEAN DEFAULT FALSE,
    ap_id                   TEXT,
    ap_profile_id           TEXT UNIQUE,
    ap_public_url           TEXT,
    ap_followers_url        TEXT,
    ap_following_url        TEXT,
    ap_domain               TEXT,
    ap_preferred_username   TEXT,
    ap_discoverable         BOOLEAN DEFAULT TRUE,
    ap_fetched_at           TIMESTAMPTZ,
    ap_deleted_at           TIMESTAMPTZ,
    ap_inbox_url            TEXT,
    ap_outbox_url           TEXT,
    ap_moderators_url       TEXT,
    banned                  BOOLEAN DEFAULT FALSE,
    searchable              BOOLEAN DEFAULT TRUE,
    show_posts_in_children  BOOLEAN DEFAULT FALSE,
    search_vector           TSVECTOR
);

-- 80. feed_item — Communities in a feed
CREATE TABLE feed_item (
    feed_id                 BIGINT NOT NULL REFERENCES feed(id) ON DELETE CASCADE,
    community_id            BIGINT NOT NULL REFERENCES community(id) ON DELETE CASCADE,
    PRIMARY KEY (feed_id, community_id)
);

-- 81. feed_join_request — Pending feed join requests
CREATE TABLE feed_join_request (
    id                      BIGSERIAL PRIMARY KEY,
    user_id                 BIGINT REFERENCES "user"(id) ON DELETE SET NULL,
    feed_id                 BIGINT REFERENCES feed(id) ON DELETE SET NULL,
    message                 TEXT,
    created_at              TIMESTAMPTZ DEFAULT NOW(),
    processed               BOOLEAN DEFAULT FALSE,
    accepted                BOOLEAN DEFAULT FALSE
);

-- =====================================================================
-- INDEXES
-- =====================================================================

-- --- Instance indexes ---
CREATE INDEX idx_instance_trusted ON instance (trusted) WHERE trusted = TRUE;
CREATE INDEX idx_instance_silenced ON instance (silenced) WHERE silenced = TRUE;
CREATE INDEX idx_instance_last_seen ON instance (last_seen);
CREATE INDEX idx_instance_active ON instance (domain) WHERE gone_forever = FALSE AND dormant = FALSE;
CREATE INDEX idx_instance_popular ON instance (popular) WHERE popular = TRUE;

-- --- User indexes ---
CREATE INDEX idx_user_user_name ON "user" (user_name);
CREATE INDEX idx_user_alt_user_name ON "user" (alt_user_name);
CREATE INDEX idx_user_email ON "user" (email);
CREATE INDEX idx_user_verification_token ON "user" (verification_token) WHERE verification_token IS NOT NULL;
CREATE INDEX idx_user_banned ON "user" (banned) WHERE banned = TRUE;
CREATE INDEX idx_user_deleted_by ON "user" (deleted_by);
CREATE INDEX idx_user_last_seen ON "user" (last_seen);
CREATE INDEX idx_user_instance_id ON "user" (instance_id);
CREATE INDEX idx_user_avatar_id ON "user" (avatar_id);
CREATE INDEX idx_user_cover_id ON "user" (cover_id);
CREATE INDEX idx_user_bot ON "user" (bot) WHERE bot = TRUE;
CREATE INDEX idx_user_bot_override ON "user" (bot_override) WHERE bot_override = TRUE;
CREATE INDEX idx_user_suppress_crossposts ON "user" (suppress_crossposts) WHERE suppress_crossposts = TRUE;
CREATE INDEX idx_user_rss_token ON "user" (rss_token) WHERE rss_token IS NOT NULL;
CREATE INDEX idx_user_ap_id ON "user" (ap_id) WHERE ap_id IS NOT NULL;
CREATE INDEX idx_user_ap_profile_id ON "user" (ap_profile_id) WHERE ap_profile_id IS NOT NULL;
CREATE INDEX idx_user_google_oauth_id ON "user" (google_oauth_id) WHERE google_oauth_id IS NOT NULL;
CREATE INDEX idx_user_mastodon_oauth_id ON "user" (mastodon_oauth_id) WHERE mastodon_oauth_id IS NOT NULL;
CREATE INDEX idx_user_discord_oauth_id ON "user" (discord_oauth_id) WHERE discord_oauth_id IS NOT NULL;
CREATE INDEX idx_user_language_id ON "user" (language_id);
CREATE INDEX idx_user_created ON "user" (created);

-- User trigram search
CREATE INDEX idx_user_name_trgm ON "user" USING gin (user_name gin_trgm_ops);
CREATE INDEX idx_user_alt_name_trgm ON "user" USING gin (alt_user_name gin_trgm_ops);

-- --- Community indexes ---
CREATE INDEX idx_community_name ON community (name);
CREATE INDEX idx_community_instance_id ON community (instance_id);
CREATE INDEX idx_community_user_id ON community (user_id);
CREATE INDEX idx_community_topic_id ON community (topic_id);
CREATE INDEX idx_community_ap_id ON community (ap_id) WHERE ap_id IS NOT NULL;
CREATE INDEX idx_community_created_at ON community (created_at);
CREATE INDEX idx_community_last_active ON community (last_active);
CREATE INDEX idx_community_nsfw ON community (nsfw) WHERE nsfw = TRUE;
CREATE INDEX idx_community_searchable ON community (searchable) WHERE searchable = TRUE;

-- Community trigram search
CREATE INDEX idx_community_name_trgm ON community USING gin (name gin_trgm_ops);
CREATE INDEX idx_community_title_trgm ON community USING gin (title gin_trgm_ops);

-- --- Post indexes ---
CREATE INDEX idx_post_user_id ON post (user_id);
CREATE INDEX idx_post_community_id ON post (community_id);
CREATE INDEX idx_post_image_id ON post (image_id);
CREATE INDEX idx_post_domain_id ON post (domain_id);
CREATE INDEX idx_post_instance_id ON post (instance_id);
CREATE INDEX idx_post_language_id ON post (language_id);
CREATE INDEX idx_post_status ON post (status);
CREATE INDEX idx_post_deleted ON post (deleted) WHERE deleted = TRUE;
CREATE INDEX idx_post_deleted_by ON post (deleted_by) WHERE deleted_by IS NOT NULL;
CREATE INDEX idx_post_reply_count ON post (reply_count);
CREATE INDEX idx_post_score ON post (score);
CREATE INDEX idx_post_nsfw ON post (nsfw) WHERE nsfw = TRUE;
CREATE INDEX idx_post_nsfl ON post (nsfl) WHERE nsfl = TRUE;
CREATE INDEX idx_post_sticky ON post (sticky) WHERE sticky = TRUE;
CREATE INDEX idx_post_instance_sticky ON post (instance_sticky) WHERE instance_sticky = TRUE;
CREATE INDEX idx_post_ai_generated ON post (ai_generated) WHERE ai_generated = TRUE;
CREATE INDEX idx_post_indexable ON post (indexable) WHERE indexable = TRUE;
CREATE INDEX idx_post_from_bot ON post (from_bot) WHERE from_bot = TRUE;
CREATE INDEX idx_post_private ON post (private) WHERE private = TRUE;
CREATE INDEX idx_post_created_at ON post (created_at);
CREATE INDEX idx_post_posted_at ON post (posted_at);
CREATE INDEX idx_post_last_active ON post (last_active);
CREATE INDEX idx_post_ranking ON post (ranking);
CREATE INDEX idx_post_ranking_scaled ON post (ranking_scaled);
CREATE INDEX idx_post_scheduled_for ON post (scheduled_for) WHERE scheduled_for IS NOT NULL;
CREATE INDEX idx_post_stop_repeating ON post (stop_repeating) WHERE stop_repeating = FALSE;
CREATE INDEX idx_post_ap_id ON post (ap_id) WHERE ap_id IS NOT NULL;
CREATE INDEX idx_post_community_created ON post (community_id, created_at DESC);
CREATE INDEX idx_post_community_score ON post (community_id, score DESC);
CREATE INDEX idx_post_community_ranking ON post (community_id, ranking_scaled DESC);
CREATE INDEX idx_post_title_trgm ON post USING gin (title gin_trgm_ops);

-- --- Post reply indexes ---
CREATE INDEX idx_post_reply_user_id ON post_reply (user_id);
CREATE INDEX idx_post_reply_post_id ON post_reply (post_id);
CREATE INDEX idx_post_reply_community_id ON post_reply (community_id);
CREATE INDEX idx_post_reply_domain_id ON post_reply (domain_id);
CREATE INDEX idx_post_reply_image_id ON post_reply (image_id);
CREATE INDEX idx_post_reply_parent_id ON post_reply (parent_id);
CREATE INDEX idx_post_reply_root_id ON post_reply (root_id);
CREATE INDEX idx_post_reply_instance_id ON post_reply (instance_id);
CREATE INDEX idx_post_reply_language_id ON post_reply (language_id);
CREATE INDEX idx_post_reply_score ON post_reply (score);
CREATE INDEX idx_post_reply_indexable ON post_reply (indexable) WHERE indexable = TRUE;
CREATE INDEX idx_post_reply_nsfw ON post_reply (nsfw) WHERE nsfw = TRUE;
CREATE INDEX idx_post_reply_private ON post_reply (private) WHERE private = TRUE;
CREATE INDEX idx_post_reply_created_at ON post_reply (created_at);
CREATE INDEX idx_post_reply_posted_at ON post_reply (posted_at);
CREATE INDEX idx_post_reply_deleted ON post_reply (deleted) WHERE deleted = TRUE;
CREATE INDEX idx_post_reply_deleted_by ON post_reply (deleted_by) WHERE deleted_by IS NOT NULL;
CREATE INDEX idx_post_reply_sticky ON post_reply (sticky) WHERE sticky = TRUE;
CREATE INDEX idx_post_reply_from_bot ON post_reply (from_bot) WHERE from_bot = TRUE;
CREATE INDEX idx_post_reply_ranking ON post_reply (ranking);
CREATE INDEX idx_post_reply_ap_id ON post_reply (ap_id) WHERE ap_id IS NOT NULL;
CREATE INDEX idx_post_reply_path_gin ON post_reply USING gin (path);
CREATE INDEX idx_post_reply_body_trgm ON post_reply USING gin (body gin_trgm_ops);

-- --- Full-text search GIN indexes ---
CREATE INDEX idx_community_search_vector ON community USING gin (search_vector);
CREATE INDEX idx_user_search_vector ON "user" USING gin (search_vector);
CREATE INDEX idx_post_search_vector ON post USING gin (search_vector);
CREATE INDEX idx_post_reply_search_vector ON post_reply USING gin (search_vector);
CREATE INDEX idx_feed_search_vector ON feed USING gin (search_vector);

-- --- Conversation/Chat indexes ---
CREATE INDEX idx_conversation_user_id ON conversation (user_id);
CREATE INDEX idx_chat_message_conversation_id ON chat_message (conversation_id);
CREATE INDEX idx_chat_message_user_id ON chat_message (user_id);

-- --- Community member indexes ---
CREATE INDEX idx_community_member_user_id ON community_member (user_id);
CREATE INDEX idx_community_member_community_id ON community_member (community_id);

-- --- Community ban indexes ---
CREATE INDEX idx_community_ban_user_id ON community_ban (user_id);
CREATE INDEX idx_community_ban_community_id ON community_ban (community_id);

-- --- Community wiki indexes ---
CREATE INDEX idx_community_wiki_page_community_id ON community_wiki_page (community_id);
CREATE INDEX idx_community_wiki_page_user_id ON community_wiki_page (user_id);
CREATE INDEX idx_community_wiki_page_revision_page_id ON community_wiki_page_revision (page_id);
CREATE INDEX idx_community_wiki_page_revision_user_id ON community_wiki_page_revision (user_id);

-- --- User follower indexes ---
CREATE INDEX idx_user_follower_user_id ON user_follower (user_id);
CREATE INDEX idx_user_follower_follower_id ON user_follower (follower_id);

-- --- User note indexes ---
CREATE INDEX idx_user_note_user_id ON user_note (user_id);
CREATE INDEX idx_user_note_target_id ON user_note (target_id);

-- --- User extra field indexes ---
CREATE INDEX idx_user_extra_field_user_id ON user_extra_field (user_id);

-- --- Community invitation indexes ---
CREATE INDEX idx_community_invitation_community_id ON community_invitation (community_id);
CREATE INDEX idx_community_invitation_user_id ON community_invitation (user_id);
CREATE INDEX idx_community_theme_allowed_community_id ON community_theme_allowed (community_id);
CREATE INDEX idx_community_theme_allowed_user_id ON community_theme_allowed (user_id);

-- --- Community join request indexes ---
CREATE INDEX idx_community_join_request_user_id ON community_join_request (user_id);
CREATE INDEX idx_community_join_request_community_id ON community_join_request (community_id);

-- --- User follow request indexes ---
CREATE INDEX idx_user_follow_request_user_id ON user_follow_request (user_id);
CREATE INDEX idx_user_follow_request_target_id ON user_follow_request (target_id);

-- --- User registration indexes ---
CREATE INDEX idx_user_registration_user_name ON user_registration (user_name);
CREATE INDEX idx_user_registration_email ON user_registration (email);
CREATE INDEX idx_user_registration_approved ON user_registration (approved) WHERE approved = FALSE;

-- --- Passkey indexes ---
CREATE INDEX idx_passkey_user_id ON passkey (user_id);

-- --- Activity log indexes ---
CREATE INDEX idx_activity_log_user_id ON activity_log (user_id);
CREATE INDEX idx_activity_log_created_at ON activity_log (created_at);
CREATE INDEX idx_activity_log_action ON activity_log (action);

-- --- Activity pub log indexes ---
CREATE INDEX idx_activity_pub_log_created_at ON activity_pub_log (created_at);
CREATE INDEX idx_activity_pub_log_status ON activity_pub_log (status);
CREATE INDEX idx_activity_pub_log_activity_type ON activity_pub_log (activity_type);
CREATE INDEX idx_activity_pub_log_source_instance_id ON activity_pub_log (source_instance_id);
CREATE INDEX idx_activity_pub_log_target_instance_id ON activity_pub_log (target_instance_id);

-- --- Post vote indexes ---
CREATE INDEX idx_post_vote_user_id ON post_vote (user_id);
CREATE INDEX idx_post_vote_post_id ON post_vote (post_id);
CREATE INDEX idx_post_vote_created_at ON post_vote (created_at);

-- --- Post reply vote indexes ---
CREATE INDEX idx_post_reply_vote_user_id ON post_reply_vote (user_id);
CREATE INDEX idx_post_reply_vote_post_reply_id ON post_reply_vote (post_reply_id);
CREATE INDEX idx_post_reply_vote_created_at ON post_reply_vote (created_at);

-- --- Post boost indexes ---
CREATE INDEX idx_post_boost_user_id ON post_boost (user_id);
CREATE INDEX idx_post_boost_post_id ON post_boost (post_id);
CREATE INDEX idx_post_boost_created_at ON post_boost (created_at);

-- --- Notification indexes ---
CREATE INDEX idx_notification_user_id ON notification (user_id);
CREATE INDEX idx_notification_notif_type ON notification (notif_type);
CREATE INDEX idx_notification_subtype ON notification (subtype);
CREATE INDEX idx_notification_created_at ON notification (created_at);
CREATE INDEX idx_notification_unread ON notification (user_id, read) WHERE read = FALSE;

-- --- Report indexes ---
CREATE INDEX idx_report_reporter_id ON report (reporter_id);
CREATE INDEX idx_report_status ON report (status);
CREATE INDEX idx_report_type ON report (type);
CREATE INDEX idx_report_created_at ON report (created_at);

-- --- Notification subscription indexes ---
CREATE INDEX idx_notification_subscription_user_id ON notification_subscription (user_id);
CREATE INDEX idx_notification_subscription_notif_type ON notification_subscription (notif_type);

-- --- Scheduled post indexes ---
CREATE INDEX idx_scheduled_post_user_id ON scheduled_post (user_id);
CREATE INDEX idx_scheduled_post_scheduled_for ON scheduled_post (scheduled_for);

-- --- Poll indexes ---
CREATE INDEX idx_poll_choice_post_id ON poll_choice (post_id);
CREATE INDEX idx_poll_choice_vote_poll_choice_id ON poll_choice_vote (poll_choice_id);
CREATE INDEX idx_poll_choice_vote_user_id ON poll_choice_vote (user_id);

-- --- Event indexes ---
CREATE INDEX idx_event_post_id ON event (post_id);
CREATE INDEX idx_event_community_id ON event (community_id);
CREATE INDEX idx_event_user_id ON event (user_id);
CREATE INDEX idx_event_event_start ON event (event_start);

-- --- Mod log indexes ---
CREATE INDEX idx_mod_log_post_id ON mod_log (post_id);
CREATE INDEX idx_mod_log_post_reply_id ON mod_log (post_reply_id);
CREATE INDEX idx_mod_log_community_id ON mod_log (community_id);
CREATE INDEX idx_mod_log_user_id ON mod_log (user_id);
CREATE INDEX idx_mod_log_target_user_id ON mod_log (target_user_id);
CREATE INDEX idx_mod_log_created_at ON mod_log (created_at);

-- --- IP ban indexes ---
CREATE INDEX idx_ip_ban_ip_address ON ip_ban (ip_address);
CREATE INDEX idx_ip_ban_user_id ON ip_ban (user_id);
-- NOTE: cannot use NOW() in a partial-index predicate (volatile); index the columns directly
CREATE INDEX idx_ip_ban_active ON ip_ban (ip_address, expires_at);

-- --- Filter indexes ---
CREATE INDEX idx_filter_user_id ON filter (user_id);
CREATE INDEX idx_filter_community_id ON filter (community_id);

-- --- Send queue indexes ---
CREATE INDEX idx_send_queue_instance_id ON send_queue (instance_id);
CREATE INDEX idx_send_queue_sent ON send_queue (sent) WHERE sent = FALSE;
CREATE INDEX idx_send_queue_created_at ON send_queue (created_at);
CREATE INDEX idx_send_queue_batch_id ON send_queue (batch_id);

-- --- Activity batch indexes ---
CREATE INDEX idx_activity_batch_instance_id ON activity_batch (instance_id);
CREATE INDEX idx_activity_batch_created_at ON activity_batch (created_at);

-- --- Feed indexes ---
CREATE INDEX idx_feed_user_id ON feed (user_id);
CREATE INDEX idx_feed_name ON feed (name);
CREATE INDEX idx_feed_machine_name ON feed (machine_name);
CREATE INDEX idx_feed_instance_id ON feed (instance_id);
CREATE INDEX idx_feed_parent_feed_id ON feed (parent_feed_id);
CREATE INDEX idx_feed_is_instance_feed ON feed (is_instance_feed) WHERE is_instance_feed = TRUE;
CREATE INDEX idx_feed_public ON feed (public) WHERE public = TRUE;
CREATE INDEX idx_feed_ap_id ON feed (ap_id) WHERE ap_id IS NOT NULL;
CREATE INDEX idx_feed_created_at ON feed (created_at);

-- --- Feed item indexes ---
CREATE INDEX idx_feed_item_feed_id ON feed_item (feed_id);
CREATE INDEX idx_feed_item_community_id ON feed_item (community_id);

-- --- Feed join request indexes ---
CREATE INDEX idx_feed_join_request_user_id ON feed_join_request (user_id);
CREATE INDEX idx_feed_join_request_feed_id ON feed_join_request (feed_id);

-- --- Community flair indexes ---
CREATE INDEX idx_community_flair_community_id ON community_flair (community_id);
CREATE INDEX idx_community_flair_block_user_id ON community_flair_block (user_id);
CREATE INDEX idx_community_flair_block_flair_id ON community_flair_block (flair_id);
CREATE INDEX idx_user_flair_user_id ON user_flair (user_id);
CREATE INDEX idx_user_flair_community_flair_id ON user_flair (community_flair_id);

-- --- Community language indexes ---
CREATE INDEX idx_community_language_community_id ON community_language (community_id);
CREATE INDEX idx_community_language_language_id ON community_language (language_id);

-- --- User role indexes ---
CREATE INDEX idx_user_role_user_id ON user_role (user_id);
CREATE INDEX idx_user_role_role_id ON user_role (role_id);

-- --- Domain block indexes ---
CREATE INDEX idx_domain_block_domain_id ON domain_block (domain_id);
CREATE INDEX idx_domain_block_user_id ON domain_block (user_id);

-- --- Cron job log indexes ---
CREATE INDEX idx_cron_job_log_job_name ON cron_job_log (job_name);
CREATE INDEX idx_cron_job_log_started_at ON cron_job_log (started_at);

-- --- Reminder indexes ---
CREATE INDEX idx_reminder_user_id ON reminder (user_id);
CREATE INDEX idx_reminder_remind_at ON reminder (remind_at);
CREATE INDEX idx_reminder_sent ON reminder (sent) WHERE sent = FALSE;

-- --- Revoked token indexes ---
CREATE INDEX idx_revoked_token_user_id ON revoked_token (user_id);
CREATE INDEX idx_revoked_token_token_hash ON revoked_token (token_hash);

-- --- Bot challenge indexes ---
CREATE INDEX idx_bot_challenge_user_id ON bot_challenge (user_id);
CREATE INDEX idx_bot_challenge_verified ON bot_challenge (verified) WHERE verified = FALSE;

-- --- Archived post reply indexes ---
CREATE INDEX idx_archived_post_reply_post_id ON archived_post_reply (post_id);

-- --- File indexes ---
CREATE INDEX idx_file_user_id ON file (user_id);
CREATE INDEX idx_file_community_id ON file (community_id);
CREATE INDEX idx_file_post_id ON file (post_id);
CREATE INDEX idx_file_avatar_for_user ON file (avatar_for_user) WHERE avatar_for_user IS NOT NULL;
CREATE INDEX idx_file_cover_for_user ON file (cover_for_user) WHERE cover_for_user IS NOT NULL;

-- --- Instance role/block/ban indexes ---
CREATE INDEX idx_instance_role_instance_id ON instance_role (instance_id);
CREATE INDEX idx_instance_role_user_id ON instance_role (user_id);
CREATE INDEX idx_instance_block_user_id ON instance_block (user_id);
CREATE INDEX idx_instance_block_instance_id ON instance_block (instance_id);
CREATE INDEX idx_instance_ban_user_id ON instance_ban (user_id);
CREATE INDEX idx_instance_ban_instance_id ON instance_ban (instance_id);

-- --- CMS page indexes ---
CREATE INDEX idx_cms_page_slug ON cms_page (slug);

-- --- Conversation member indexes ---
CREATE INDEX idx_conversation_member_user_id ON conversation_member (user_id);

-- =====================================================================
-- TABLE COMMENTS
-- =====================================================================

COMMENT ON TABLE instance IS 'Federated ActivityPub instances this server knows about';
COMMENT ON TABLE instance_role IS 'Admin/moderator roles assigned on specific instances';
COMMENT ON TABLE instance_block IS 'User-initiated blocks of federated instances';
COMMENT ON TABLE instance_ban IS 'Instance-level bans on users';
COMMENT ON TABLE conversation IS 'Private message conversation threads';
COMMENT ON TABLE chat_message IS 'Individual messages within a conversation';
COMMENT ON TABLE conversation_member IS 'Users participating in a conversation';
COMMENT ON TABLE tag IS 'Post tags/labels for categorization';
COMMENT ON TABLE licence IS 'Content licence definitions';
COMMENT ON TABLE language IS 'Supported interface and content languages';
COMMENT ON TABLE community_invitation IS 'Invitations to join a community';
COMMENT ON TABLE community_theme_allowed IS 'Users allowed to set community themes';
COMMENT ON TABLE file IS 'Uploaded files and media attachments';
COMMENT ON TABLE topic IS 'Community topic categories for organization';
COMMENT ON TABLE community IS 'Communities (subreddit equivalents) - the primary content grouping';
COMMENT ON TABLE passkey IS 'WebAuthn passkey credentials for passwordless login';
COMMENT ON TABLE "user" IS 'Platform users - accounts, profiles, preferences, and federation state';
COMMENT ON TABLE activity_log IS 'Audit log of user actions';
COMMENT ON TABLE post IS 'Posts - links, text, images, polls - the primary content unit';
COMMENT ON TABLE post_reply IS 'Comments/replies on posts - supports nested threading via path array';
COMMENT ON TABLE scheduled_post IS 'Posts queued for future publication';
COMMENT ON TABLE domain IS 'External domains referenced by post URLs';
COMMENT ON TABLE domain_block IS 'User blocks of external domains';
COMMENT ON TABLE community_block IS 'User-initiated blocks of communities';
COMMENT ON TABLE community_member IS 'Community membership records with role and notification prefs';
COMMENT ON TABLE community_favourite IS 'User favourited/pinned communities';
COMMENT ON TABLE community_wiki_page IS 'Community-maintained wiki pages';
COMMENT ON TABLE community_wiki_page_revision IS 'Edit history for community wiki pages';
COMMENT ON TABLE user_follower IS 'User follow relationships (social graph)';
COMMENT ON TABLE community_ban IS 'Community-level bans on users';
COMMENT ON TABLE user_note IS 'Moderator notes about users';
COMMENT ON TABLE user_extra_field IS 'Custom fields on user profiles';
COMMENT ON TABLE user_block IS 'User-to-user blocks';
COMMENT ON TABLE settings IS 'Site-wide configuration (singleton row)';
COMMENT ON TABLE interest IS 'Hierarchical interest categories for discovery';
COMMENT ON TABLE community_join_request IS 'Pending requests to join private communities';
COMMENT ON TABLE user_follow_request IS 'Pending follow requests for protected accounts';
COMMENT ON TABLE user_registration IS 'Pending user registration applications';
COMMENT ON TABLE post_vote IS 'Upvotes and downvotes on posts';
COMMENT ON TABLE post_reply_vote IS 'Upvotes and downvotes on replies';
COMMENT ON TABLE activity_pub_log IS 'ActivityPub activity send/receive log for debugging';
COMMENT ON TABLE filter IS 'User-defined content filters (keyword/community/user)';
COMMENT ON TABLE role IS 'RBAC role definitions';
COMMENT ON TABLE role_permission IS 'Permissions assigned to roles';
COMMENT ON TABLE user_role IS 'User-to-role assignments';
COMMENT ON TABLE notification IS 'User notifications (mentions, replies, follows, etc.)';
COMMENT ON TABLE report IS 'User-submitted content reports';
COMMENT ON TABLE notification_subscription IS 'Subscriptions to notification events';
COMMENT ON TABLE poll IS 'Poll configuration for posts';
COMMENT ON TABLE poll_choice IS 'Individual choices/options in a poll';
COMMENT ON TABLE poll_choice_vote IS 'Individual votes on poll choices';
COMMENT ON TABLE event IS 'Calendar events attached to posts';
COMMENT ON TABLE post_bookmark IS 'User bookmarks on posts';
COMMENT ON TABLE post_reply_bookmark IS 'User bookmarks on replies';
COMMENT ON TABLE mod_log IS 'Moderator action audit log';
COMMENT ON TABLE ip_ban IS 'IP address bans';
COMMENT ON TABLE site IS 'Site metadata (legacy multi-site support)';
COMMENT ON TABLE feed IS 'Curated content feeds - aggregations of communities';
COMMENT ON TABLE feed_item IS 'Communities belonging to a feed';
COMMENT ON TABLE feed_join_request IS 'Pending requests to join private feeds';
COMMENT ON TABLE community_flair IS 'Flair labels assignable to users in a community';
COMMENT ON TABLE community_flair_block IS 'User blocks of specific community flairs';
COMMENT ON TABLE user_flair IS 'Flair assignments for users in communities';
COMMENT ON TABLE send_queue IS 'Outgoing ActivityPub activity send queue';
COMMENT ON TABLE activity_batch IS 'Batch grouping for outgoing ActivityPub activities';
COMMENT ON TABLE blocked_image IS 'Blocked image URLs with optional purge actions';
COMMENT ON TABLE cms_page IS 'CMS static pages (legal, about, etc.)';
COMMENT ON TABLE instance_chooser IS 'Instance chooser/portal entries for new user signup';
COMMENT ON TABLE reminder IS 'User-set reminders tied to posts';
COMMENT ON TABLE emoji IS 'Custom emoji definitions';
COMMENT ON TABLE archived_post_reply IS 'Archived/soft-deleted reply data';
COMMENT ON TABLE cron_job_log IS 'Cron job execution history';
COMMENT ON TABLE revoked_token IS 'Revoked authentication tokens';
COMMENT ON TABLE bot_challenge IS 'Bot detection challenges';
COMMENT ON TABLE post_boost IS 'Post boosts/reblogs';
COMMENT ON TABLE post_tag IS 'Post-to-tag many-to-many associations';
COMMENT ON TABLE post_flair IS 'Post-to-flair many-to-many associations';
COMMENT ON TABLE community_language IS 'Languages allowed in a community';
COMMENT ON TABLE read_posts IS 'Tracks which posts a user has read';
COMMENT ON TABLE hidden_posts IS 'Posts hidden by a user';
COMMENT ON TABLE post_file IS 'Gallery images associated with a post';
