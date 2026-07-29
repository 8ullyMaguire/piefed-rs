# API_REFERENCE.md — Complete API Reference for pyfedi-rs

## Base URL
```
http://localhost:8080
```

## Authentication
Currently placeholder. Token returned as `"token-{user_id}"`. Include in header:
```
Authorization: Bearer token-xxx
```

---

## Endpoints

### Health Check
```
GET /api/health
Response: {"status": "ok", "version": "1.7.0", "name": "pyfedi-rs"}
```

### Auth

#### Register
```
POST /api/auth/register
Body: {"username": "string", "email": "string", "password": "string"}
Response: {"user_id": "uuid", "username": "string", "token": "string"}
Errors: 409 (username/email taken)
```

#### Login
```
POST /api/auth/login
Body: {"username": "string", "password": "string"}
Response: {"user_id": "uuid", "username": "string", "token": "string"}
Errors: 401 (invalid credentials)
```

### Communities

#### List Communities
```
GET /api/communities
Response: [{"id": "uuid", "name": "string", "title": "string", "description": "string|null"}]
```

#### Create Community
```
POST /api/communities
Body: {"name": "string", "title": "string", "description": "string|null"}
Response: {"id": "uuid", "name": "string", "title": "string", "description": "string|null"}
Errors: 409 (name taken)
```

#### Get Community Settings
```
GET /api/communities/{id}/settings
Response: {"id": "uuid", "name": "string", "title": "string", "sidebar": "string|null", 
           "is_private": bool, "is_nsfw": bool, "posting_rules": "string|null", "subscriber_count": int}
Errors: 404 (not found)
```

#### Update Community Settings
```
POST /api/communities/{id}/settings
Body: {"title": "string|null", "description": "string|null", "sidebar": "string|null",
       "is_private": bool|null, "is_nsfw": bool|null, "posting_rules": "string|null"}
Response: (same as GET)
```

### Posts

#### List Posts
```
GET /api/posts
Response: [{"id": "uuid", "title": "string", "body": "string|null", "url": "string|null",
            "community_id": "uuid", "author_id": "uuid", "created_at": "timestamp"}]
```

#### Create Post
```
POST /api/posts
Body: {"title": "string", "body": "string|null", "url": "string|null", "community_id": "uuid"}
Response: {"id": "uuid", "title": "string", "body": "string|null", "url": "string|null",
           "community_id": "uuid", "author_id": "uuid", "created_at": "timestamp"}
Errors: 400 (FK violation if community_id invalid)
```

#### Move Post
```
POST /api/posts/move
Body: {"post_id": "uuid", "to_community_id": "uuid"}
Response: {"post_id": "uuid", "from_community_id": "uuid", "to_community_id": "uuid", "moved": true}
Errors: 400 (same community), 404 (post not found)
```

#### Schedule Post
```
POST /api/posts/schedule
Body: {"title": "string", "body": "string|null", "url": "string|null", 
       "community_id": "uuid", "scheduled_at": "timestamp"}
Response: {"id": "uuid", "title": "string", "community_id": "uuid", 
           "scheduled_at": "timestamp", "status": "pending"}
```

#### List Scheduled Posts
```
GET /api/posts/scheduled
Response: [{"id": "uuid", "title": "string", "community_id": "uuid", 
            "scheduled_at": "timestamp", "status": "pending"}]
```

#### Cancel Scheduled Post
```
POST /api/posts/scheduled/{id}/cancel
Response: {"status": "ok", "cancelled": true}
```

### Voting

#### Vote on Post
```
POST /api/vote
Body: {"post_id": "uuid", "value": 1|-1|0}
Response: {"post_id": "uuid", "score": int, "user_vote": int}
```

### Comments

#### List Comments
```
GET /api/comments?post_id={uuid}
Response: [{"id": "uuid", "post_id": "uuid", "body": "string", "author_id": "uuid",
            "parent_id": "uuid|null", "score": int, "created_at": "timestamp"}]
```

#### Create Comment
```
POST /api/comments
Body: {"post_id": "uuid", "body": "string", "parent_id": "uuid|null"}
Response: {"id": "uuid", "post_id": "uuid", "body": "string", "author_id": "uuid",
           "parent_id": "uuid|null", "score": 0, "created_at": "timestamp"}
```

### Reactions

#### Toggle Reaction
```
POST /api/reactions
Body: {"target_type": "post|comment", "target_id": "uuid", "emoji": "string"}
Response: {"target_id": "uuid", "emoji": "string", "count": int, "user_reacted": bool}
```

#### List Reactions
```
GET /api/reactions?target_type={type}&target_id={uuid}
Response: [{"target_id": "uuid", "emoji": "string", "count": int, "user_reacted": false}]
```

### Polls

#### Create Poll
```
POST /api/polls
Body: {"post_id": "uuid", "question": "string", "options": ["string", ...], 
       "expires_at": "timestamp|null"}
Response: {"id": "uuid", "post_id": "uuid", "question": "string", 
           "options": [{"text": "string", "votes": 0, "percentage": 0.0}, ...],
           "total_votes": 0, "expires_at": "timestamp|null", "created_at": "timestamp"}
```

#### Vote on Poll
```
POST /api/polls/vote
Body: {"poll_id": "uuid", "option_index": int}
Response: (same as create, with updated votes)
```

### Search

#### Search Posts and Communities
```
GET /api/search?q={term}
Response: {"posts": [...], "communities": [...]}
```

### Tags

#### List Tags
```
GET /api/tags
Response: [{"id": "uuid", "name": "string", "post_count": int}]
```

#### Create Tag
```
POST /api/tags
Body: {"name": "string"}
Response: {"id": "uuid", "name": "string", "post_count": 0}
Errors: 409 (name taken)
```

### Hashtags

#### Trending Hashtags
```
GET /api/hashtags/trending
Response: [{"name": "string", "post_count": int}]
```

#### Search Hashtags
```
GET /api/hashtags/search?q={term}
Response: [{"name": "string", "post_count": int}]
```

### Events

#### List Events
```
GET /api/events
Response: [{"id": "uuid", "title": "string", "body": "string|null", "community_id": "uuid",
            "author_id": "uuid", "event_start": "timestamp", "event_end": "timestamp|null",
            "location": "string|null", "created_at": "timestamp"}]
```

#### Create Event
```
POST /api/events
Body: {"title": "string", "body": "string|null", "community_id": "uuid",
       "event_start": "timestamp", "event_end": "timestamp|null", "location": "string|null"}
Response: (same as list item)
```

### Media

#### Upload Media
```
POST /api/media
Content-Type: multipart/form-data
Field: file
Response: {"id": "uuid", "url": "string", "filename": "string", 
           "content_type": "string", "size": int, "created_at": "timestamp"}
```

#### List Media
```
GET /api/media
Response: [{"id": "uuid", "url": "string", "filename": "string", 
            "content_type": "string", "size": int, "created_at": "timestamp"}]
```

### Video

#### Upload Video
```
POST /api/video
Content-Type: multipart/form-data
Field: file
Response: {"id": "uuid", "url": "string", "filename": "string", 
           "thumbnail_url": "string|null", "duration_secs": "int|null", 
           "size": int, "created_at": "timestamp"}
```

### Notifications

#### List Notifications
```
GET /api/notifications
Response: [{"id": "uuid", "notification_type": "string", "message": "string",
            "read": bool, "link": "string|null", "created_at": "timestamp"}]
```

#### Mark Read
```
POST /api/notifications/{id}/read
Response: {"status": "ok"}
```

#### Mark All Read
```
POST /api/notifications/read-all
Response: {"status": "ok"}
```

### User Settings

#### Get Settings
```
GET /api/settings
Response: {"user_id": "uuid", "display_name": "string|null", "bio": "string|null",
           "theme": "string|null", "language": "en", "email_notifications": true}
```

#### Update Settings
```
POST /api/settings
Body: {"display_name": "string|null", "bio": "string|null", "theme": "string|null",
       "language": "string|null", "email_notifications": bool|null}
Response: (same as GET)
```

### Profile

#### Get Profile
```
GET /api/user/{username}
Response: {"user_id": "uuid", "username": "string", "display_name": "string|null",
           "bio": "string|null", "pronouns": "string|null", 
           "avatar_url": "string|null", "banner_url": "string|null",
           "post_count": int, "comment_count": int, 
           "follower_count": int, "following_count": int, "created_at": "timestamp"}
Errors: 404 (user not found)
```

#### Update Profile
```
POST /api/user/settings/profile
Body: {"display_name": "string|null", "bio": "string|null", "pronouns": "string|null",
       "avatar_url": "string|null", "banner_url": "string|null"}
Response: (same as GET)
```

#### Follow User
```
POST /api/user/{username}/follow
Response: {"status": "ok", "following": true}
Errors: 404 (user not found)
```

#### Unfollow User
```
POST /api/user/{username}/unfollow
Response: {"status": "ok", "following": false}
```

### Favorites

#### Toggle Favorite
```
POST /api/favorites
Body: {"target_type": "post|comment|community", "target_id": "uuid"}
Response: {"target_type": "string", "target_id": "uuid", "favorited": bool}
```

#### List Favorites
```
GET /api/favorites?type={post|comment|community}
Response: [{"target_type": "string", "target_id": "uuid", "created_at": "timestamp"}]
```

### Chat

#### WebSocket
```
WS /api/chat/ws
Messages: text frames echoed back
```

#### Create Conversation
```
POST /api/chat/conversations
Body: {"participant_ids": ["uuid", ...]}
Response: {"id": "uuid", "participants": ["uuid", ...], "last_message": "string|null"}
```

#### Send Message
```
POST /api/chat/messages
Body: {"conversation_id": "uuid", "body": "string"}
Response: {"id": "uuid", "conversation_id": "uuid", "sender_id": "uuid", "body": "string"}
```

#### List Messages
```
GET /api/chat/messages/{conversation_id}
Response: [{"id": "uuid", "conversation_id": "uuid", "sender_id": "uuid", "body": "string"}]
```

### Modlog

#### List Mod Log
```
GET /api/modlog
Response: [{"id": "uuid", "action": "string", "target_type": "string", "target_id": "uuid",
            "reason": "string|null", "moderator_id": "uuid", "created_at": "timestamp"}]
```

### Admin - Instance Blocking

#### Block Instance
```
POST /api/admin/instance/block
Body: {"domain": "string", "reason": "string|null"}
Response: {"domain": "string", "blocked": true}
```

#### Unblock Instance
```
GET /api/admin/instance/unblock/{domain}
Response: {"domain": "string", "blocked": false}
```

#### List Blocked Instances
```
GET /api/admin/instance/blocks
Response: ["domain1.com", "domain2.com", ...]
```

---

## ActivityPub Endpoints (Root-level)

### User Actor
```
GET /user/{username}
Accept: application/activity+json
Response: {
  "@context": "https://www.w3.org/ns/activitystreams",
  "id": "https://example.com/user/{uuid}",
  "type": "Person",
  "preferredUsername": "username",
  "inbox": "https://example.com/user/{uuid}/inbox",
  "outbox": "https://example.com/user/{uuid}/outbox"
}
```

### Community Actor
```
GET /community/{name}
Accept: application/activity+json
Response: {
  "@context": "https://www.w3.org/ns/activitystreams",
  "id": "https://example.com/community/{uuid}",
  "type": "Group",
  "preferredUsername": "name",
  "name": "title",
  "inbox": "https://example.com/community/{uuid}/inbox"
}
```

### WebFinger
```
GET /.well-known/webfinger?resource=acct:{user}@{domain}
Response: {
  "subject": "acct:{user}@{domain}",
  "aliases": ["https://{domain}/user/{user}"],
  "links": [{"rel": "self", "type": "application/activity+json", 
             "href": "https://{domain}/user/{user}"}]
}
```

---

## RSS Endpoints (Root-level)

### Community Feed
```
GET /community/{name}/rss
Response: XML RSS 2.0 feed
Content-Type: text/html (should be application/rss+xml)
```

---

## Error Codes

| Code | Meaning |
|------|---------|
| 200 | Success |
| 400 | Bad Request (invalid input) |
| 401 | Unauthorized (invalid credentials) |
| 404 | Not Found |
| 409 | Conflict (duplicate name/email) |
| 500 | Internal Server Error |
