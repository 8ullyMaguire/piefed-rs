-- V007: Pronouns, private communities, user following, community settings

-- Add pronouns and profile fields to user_settings
ALTER TABLE user_settings ADD COLUMN IF NOT EXISTS pronouns VARCHAR(50);
ALTER TABLE user_settings ADD COLUMN IF NOT EXISTS avatar_url VARCHAR(2000);
ALTER TABLE user_settings ADD COLUMN IF NOT EXISTS banner_url VARCHAR(2000);

-- User following
CREATE TABLE IF NOT EXISTS user_follows (
    follower_id UUID REFERENCES users(id) ON DELETE CASCADE,
    following_id UUID REFERENCES users(id) ON DELETE CASCADE,
    created_at TIMESTAMPTZ DEFAULT NOW(),
    PRIMARY KEY (follower_id, following_id)
);

-- Community settings
CREATE TABLE IF NOT EXISTS community_settings (
    community_id UUID PRIMARY KEY REFERENCES communities(id) ON DELETE CASCADE,
    sidebar TEXT,
    is_private BOOLEAN DEFAULT FALSE,
    is_nsfw BOOLEAN DEFAULT FALSE,
    posting_rules TEXT,
    created_at TIMESTAMPTZ DEFAULT NOW(),
    updated_at TIMESTAMPTZ DEFAULT NOW()
);

-- Community members
CREATE TABLE IF NOT EXISTS community_members (
    community_id UUID REFERENCES communities(id) ON DELETE CASCADE,
    user_id UUID REFERENCES users(id) ON DELETE CASCADE,
    role VARCHAR(20) DEFAULT 'member',
    created_at TIMESTAMPTZ DEFAULT NOW(),
    PRIMARY KEY (community_id, user_id)
);

CREATE INDEX idx_user_follows_follower ON user_follows(follower_id);
CREATE INDEX idx_user_follows_following ON user_follows(following_id);
CREATE INDEX idx_community_members_community ON community_members(community_id);
CREATE INDEX idx_community_members_user ON community_members(user_id);
