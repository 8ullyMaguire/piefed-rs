# Build FerrisFeed: A Full-Stack Code-Along Book

## Outline

### Part 0: Welcome and Foundations (~10,000 words)
**Goal**: Set up Rust, Node.js, PostgreSQL. Create the project skeleton. Hello world API.

Chapters:
- 0.1 Welcome to FerrisFeed: What we'll build
- 0.2 Setting up Rust and Cargo
- 0.3 Setting up PostgreSQL and Node.js
- 0.4 Creating the project skeleton with Cargo workspace
- 0.5 Hello world with Axum: the health endpoint
- 0.6 Adding the frontend skeleton
- 0.7 First test: verifying the health endpoint

### Part 1: Database Foundation (~12,000 words)
**Goal**: Design the schema, write migrations, connect to PostgreSQL.

Chapters:
- 1.1 Designing the users table with SQLx
- 1.2 The communities and posts tables
- 1.3 Adding indexes for performance
- 1.4 Running migrations on startup
- 1.5 Integration test: database connection

### Part 2: Auth System (~12,000 words)
**Goal**: Register, login, password hashing with argon2.

Chapters:
- 2.1 Password hashing with argon2
- 2.2 Registration endpoint
- 2.3 Login endpoint
- 2.4 Session management
- 2.5 Unit tests for password hashing
- 2.6 Integration tests for auth

### Part 3: Communities (~10,000 words)
**Goal**: Community CRUD endpoints.

Chapters:
- 3.1 Listing communities
- 3.2 Creating communities
- 3.3 Community settings (sidebar, privacy)
- 3.4 Tests for communities

### Part 4: Posts (~12,000 words)
**Goal**: Post CRUD endpoints.

Chapters:
- 4.1 Creating posts
- 4.2 Listing posts
- 4.3 Moving posts between communities
- 4.4 Scheduled posts
- 4.5 Tests for posts

### Part 5: Voting and Comments (~12,000 words)
**Goal**: Vote on posts, comment on posts.

Chapters:
- 5.1 The votes table and upsert pattern
- 5.2 Upvote and downvote endpoints
- 5.3 Calculating scores
- 5.4 Creating comments
- 5.5 Listing comments with replies
- 5.6 Tests for voting and comments

### Part 6: Search, Tags, Hashtags (~10,000 words)
**Goal**: Full-text search, tag system, trending hashtags.

Chapters:
- 6.1 Full-text search with PostgreSQL
- 6.2 Tag system
- 6.3 Trending hashtags
- 6.4 Tests for search

### Part 7: Reactions and Polls (~10,000 words)
**Goal**: Emoji reactions, polls.

Chapters:
- 7.1 The reactions table and toggle pattern
- 7.2 Emoji reaction endpoints
- 7.3 Polls with options
- 7.4 Voting on polls
- 7.5 Tests for reactions and polls

### Part 8: Notifications and Media (~10,000 words)
**Goal**: User notifications, media uploads.

Chapters:
- 8.1 Notification system
- 8.2 Media upload with multipart
- 8.3 Video upload
- 8.4 User settings
- 8.5 Tests for notifications

### Part 9: Real-Time Chat (~10,000 words)
**Goal**: WebSocket chat with conversations.

Chapters:
- 9.1 The chat schema
- 9.2 WebSocket handler
- 9.3 Creating conversations
- 9.4 Sending and listing messages
- 9.5 Tests for chat

### Part 10: Profiles and Federation (~10,000 words)
**Goal**: User profiles, following, ActivityPub stubs, RSS.

Chapters:
- 10.1 User profiles with pronouns
- 10.2 Following and unfollowing
- 10.3 ActivityPub actor endpoints
- 10.4 WebFinger discovery
- 10.5 RSS feeds
- 10.6 Favorites and bookmarks

### Part 11: Frontend Integration with Photon (~10,000 words)
**Goal**: Set up Photon, configure API client, Wire up pages.

### Part 12: Testing, Docker, Deployment (~8,000 words)
**Goal**: Full test suite, Docker container, deploy to Orange Pi.

Total: ~126,000 words

---

## Exercise Pattern

Each chapter follows this exact structure:

### Chapter N: Title
### The Goal
One paragraph explaining what you'll build.

### Red Phase - The Failing Test
A test that fails before you write the implementation.

### Tips and Hints
Small clues that point toward the solution.

### Your Turn
You open your editor and write the code.

### Green Phase - One Solution
Working code that passes the test, with explanation.

### Refactor and Try More
An optional extension challenge.

### Watch Out
Common pitfalls.
