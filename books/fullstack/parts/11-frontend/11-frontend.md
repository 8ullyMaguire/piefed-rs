# Part 11: Frontend Integration with Photon

You have built the entire FerrisFeed backend. You wrote 171 routes across twenty modules. You have users, communities, posts, comments, voting, search, tags, reactions, polls, notifications, chat, profiles, federation, RSS, and favorites. Your server compiles, your tests pass, and your database has real data.

But nobody can see it.

Your backend speaks JSON over HTTP. It returns structured data for posts, communities, and users. A human being cannot curl their way to a nice-looking feed. You need a graphical frontend -- HTML, CSS, JavaScript, buttons you can click, forms you can fill out, and pages that look like a real social media site.

This part is about connecting your Rust backend to a real SvelteKit frontend called Photon. Photon is an open-source, mobile-first, Svelte 5 frontend originally built for the Lemmy forum software. It has a clever adapter architecture that lets it talk to different backend types: Lemmy, PieFed, and Threadlight. You will learn how this adapter pattern works, how to configure Photon to point at your FerrisFeed server, and how to write a custom adapter that translates your backend's JSON responses into the format Photon's components expect.

By the end of this part, you will have a running web application. Your Rust backend will serve data through an API, and Photon will render it as a beautiful, responsive user interface. You will understand the whole pipeline from database row to browser pixel.

Here is a map of the frontend code you will work with. The Photon project lives at `~/code/js/photon/`. Inside it:

```
photon/
  src/
    lib/
      api/
        base.ts                  # Abstract BaseClient class + client type definitions
        client.svelte.ts         # Svelte 5 runes-based client factory
        types/                   # Generated TypeScript types for the API responses
          index.ts               # Re-exports from generated.ts
          generated.ts           # Auto-generated Lemmy API type definitions
        threadlight/
          adapter.ts             # ThreadlightClient — concrete adapter for threadlight backends
          adapter.test.ts        # Vitest tests for the adapter
          types.ts               # Threadlight-specific type overrides
    app/
      auth/
        index.ts                 # Re-exports profile
        profile.svelte.ts        # Profile class — manages login state, JWT, multi-account
        inbox.svelte.ts          # InboxService — polls unread counts
      instance.svelte.ts         # InstanceData — default instance URL resolution
      util.svelte.ts             # instanceToURL and other utilities
  svelte.config.js               # SvelteKit adapter configuration
  package.json                   # Dependencies and scripts
```

The files you will read and modify most are in `src/lib/api/`. That is the API client layer, and it is where your integration work happens.

---

## Chapter 11.1: Understanding the Photon Frontend Architecture (Adapter Pattern)

### The Goal

By the end of this chapter, you will understand how Photon's adapter pattern works. You will know the three layers of the API client architecture: the abstract `BaseClient` class, the concrete adapter implementations (LemmyClient, PieFedClient, ThreadlightClient), and the Svelte 5 runes store that wires everything together. You will understand why an adapter pattern is the right choice for a frontend that needs to talk to multiple backend types.

### The Problem

Photon was originally built for Lemmy, a popular federated forum platform. But the Photon developers wanted the same frontend to work with other backends too. A PieFed server exposes a different API than a Lemmy server. The endpoints have different paths. The response shapes are different. The authentication flow is different.

If Photon hard-coded every API call to match Lemmy's format, it would only work with Lemmy. Supporting a second backend would mean forking the entire frontend and maintaining two separate codebases. That is a lot of duplicated work.

The solution is the adapter pattern.

### The Adapter Pattern

An adapter is a piece of code that sits between two systems and translates their interfaces. You have a client (Photon) that expects data in a certain shape. You have a server (FerrisFeed) that returns data in a different shape. The adapter maps one to the other.

In Photon, the adapter pattern works like this:

1. **Abstract interface** (`BaseClient`): A TypeScript abstract class that declares every API method the frontend needs. Methods like `getPosts()`, `createPost()`, `login()`, `getSite()`. Each method has a specific return type. The frontend components call these methods without knowing which backend is actually running.

2. **Concrete adapters** (`ThreadlightClient`, LemmyClient, PieFedClient): Each adapter implements the `BaseClient` interface. Inside each method, the adapter makes HTTP requests to its specific backend, then maps the response into the format Photon's components expect. The ThreadlightClient hits `/api/v1/posts`. A LemmyClient would hit `/api/v3/post`. But both return a `GetPostsResponse` typed object.

3. **Factory function** (`client()`): A function in `client.svelte.ts` that reads the `PUBLIC_INSTANCE_TYPE` environment variable, picks the right adapter class, instantiates it with the right base URL and authentication headers, and returns it as a `BaseClient`.

The Svelte components never import `ThreadlightClient` directly. They call `client()` to get a `BaseClient`, then call `client.getPosts(...)`. The adapter handles the translation.

### How It Works at Runtime

When a user opens Photon in their browser, this sequence happens:

1. The browser loads the Photon app. During server-side rendering or client hydration, the app reads `env.PUBLIC_INSTANCE_URL` and `env.PUBLIC_INSTANCE_TYPE`.

2. The `DEFAULT_CLIENT_TYPE` value in `base.ts` decides which backend type to use based on `PUBLIC_INSTANCE_TYPE`. If it is `'threadlight'`, the client type is `{ name: 'threadlight', baseUrl: '/api/v1' }`.

3. When a Svelte component needs to make an API call, it calls `client()` from `client.svelte.ts`. This function reads the current profile's instance URL and client type, then creates a new adapter instance.

4. The adapter instance makes real HTTP fetch calls. It builds URLs by combining the base URL (from `PUBLIC_INSTANCE_URL`) with the adapter's API prefix (like `/api/v1`). It includes the JWT authorization header when the user is logged in.

5. The backend responds with its native JSON format. The adapter's mapping functions (`mapPost`, `mapCommunity`, `mapUser`) convert each response into the shape Photon's components expect.

6. The Svelte components render the data.

### Why This Matters for FerrisFeed

Your FerrisFeed backend has its own API structure. Your routes look like this:

```
GET  /api/posts          -> list posts
POST /api/posts          -> create a post
GET  /api/posts/{id}     -> get a single post
GET  /api/communities    -> list communities
```

These are different from Lemmy's API paths (which use `/api/v3/post`) and different from Threadlight's (which use `/api/v1/posts`). But Photon does not care about the exact paths -- it cares about the adapter. If you write a `FerrisFeedClient` adapter that implements `BaseClient`, Photon's components will work with your backend without any changes to the UI code.

### Red Phase - The Failing Test

Open your terminal and run this command to verify that the frontend cannot currently talk to your backend:

```bash
cd ~/code/js/photon
PUBLIC_INSTANCE_URL=http://localhost:8080 PUBLIC_INSTANCE_TYPE=threadlight npx vite dev --port 5173 &
sleep 3
curl -s http://localhost:5173/api/v1/posts | head -5
```

You will see a connection error or an empty response. The frontend does not know how to reach your backend because the adapter has not been configured to talk to FerrisFeed yet. The Photon dev server tries to proxy `/api/v1/` requests to the backend, but the proxy target is not set up, or the adapter's mapping does not match your backend's response format.

Actually, let us be more precise. Run this instead:

```bash
curl -s http://localhost:8080/api/health
```

If your backend is running, you see `{"status":"ok","version":"1.7.0","name":"FerrisFeed"}`. Good. Now run:

```bash
curl -s http://localhost:8080/api/posts | python3 -m json.tool 2>/dev/null | head -20
```

You see your backend's post format. It probably looks like:

```json
{
    "posts": [
        {
            "id": "uuid-here",
            "title": "Hello FerrisFeed",
            "body": "This is the first post",
            "author_id": "user-uuid"
        }
    ]
}
```

Now open `~/code/js/photon/src/lib/api/threadlight/adapter.ts` in your editor. Find the `mapPost` function around line 31. Notice that it expects fields like `p.title`, `p.body`, `p.author_id`, `p.created_at`. Compare these with your backend's actual JSON field names.

The failing test is: your backend returns data in FerrisFeed's format, but the adapter expects Threadlight's format. The adapter's `mapPost` function does not match your backend's response structure. When Photon tries to render a post, it sees `undefined` where it expects `name`, `body`, and `creator_id`. The page breaks.

### Tips and Hints

An adapter is just a translation layer. Each method in the adapter class does three things:

1. Build the URL for the API call.
2. Make the HTTP request with fetch.
3. Map the response into the expected shape.

The mapping functions (`mapPost`, `mapCommunity`, `mapUser`) are pure functions. They take one argument (the raw response from your backend) and return a new object that matches Photon's expected format. You can test them in isolation by passing mock data to them.

Photon's expected formats are based on the Lemmy API types defined in `src/lib/api/types/generated.ts`. These types define interfaces like `PostView`, `CommunityView`, `PersonView`. Each adapter must return objects that match these interfaces closely enough that the Svelte components do not crash.

The three environment variables that control the frontend's connection to the backend are:

- `PUBLIC_INSTANCE_URL`: The base URL of the backend server (e.g., `http://localhost:8080`).
- `PUBLIC_INSTANCE_TYPE`: The backend type identifier (`'threadlight'`, `'lemmy'`, or `'piefedalpha'`).
- `PUBLIC_LOCK_TO_INSTANCE`: Whether to lock the frontend to a single instance (`'true'` or `'false'`).

### Your Turn

Open `~/code/js/photon/src/lib/api/base.ts`. Read the `BaseClient` abstract class from start to finish. Count how many abstract methods it declares. Note which methods have optional markers (`?`) -- those are features not every backend supports.

Open `~/code/js/photon/src/lib/api/threadlight/adapter.ts`. Read the `mapPost` function. Read the `mapCommunity` function. Read the `mapUser` function. Read the `ThreadlightClient` class. Count how many methods it implements.

Open `~/code/js/photon/src/lib/api/client.svelte.ts`. Read the `client()` factory function. Notice how it creates a `ThreadlightClient` instance. Notice how it passes the `fetchFunction` and `jwt` authentication.

Open `~/code/js/photon/svelte.config.js`. Read the adapter configuration. Notice how the `ADAPTER` environment variable selects between Node, static, Bun, and Cloudflare adapters.

When you finish reading all four files, you will understand the full pipeline from environment variable to HTTP request to rendered page. Draw a diagram on paper if it helps. The three layers are: environment config -> adapter factory -> HTTP client -> backend.

### Green Phase - One Solution

Here is a visual representation of the architecture you just read:

```
Environment Variables
  PUBLIC_INSTANCE_URL=http://localhost:8080
  PUBLIC_INSTANCE_TYPE=threadlight
                    |
                    v
  DEFAULT_CLIENT_TYPE (base.ts)
  Reads PUBLIC_INSTANCE_TYPE -> chooses { name, baseUrl }
                    |
                    v
  profile.svelte.ts -> Profile class
  Stores current instance URL, JWT, and client type
  Provides reactive $derived client via client()
                    |
                    v
  client() factory (client.svelte.ts)
  Reads current profile's instance URL and client type
  Creates new ThreadlightClient(instanceUrl, { fetchFunction, headers })
                    |
                    v
  ThreadlightClient (adapter.ts)
  Implements BaseClient
  Each method: build URL -> fetch -> map response -> return typed object
                    |
                    v
  Backend HTTP API (FerrisFeed)
  /api/posts, /api/communities, /api/auth/login, ...
                    |
                    v
  mapPost, mapCommunity, mapUser (adapter.ts helpers)
  Convert raw backend JSON -> Photon's expected type shape
                    |
                    v
  Svelte 5 Components
  Render PostView, CommunityView, PersonView data
```

The data flows down from environment variables through the adapter layer to the backend, then back up through the mapping functions to the UI components.

### Refactor and Try More

Try running the Photon test suite to see the adapter tests pass:

```bash
cd ~/code/js/photon
npx vitest run src/lib/api/threadlight/adapter.test.ts
```

You should see a green test output. The adapter tests use mock fetch functions and verify that each adapter method builds the correct URL, sends the correct request body, and returns the correctly mapped response.

Now change the `PUBLIC_INSTANCE_TYPE` to `'lemmy'` in your head. Notice that `DEFAULT_CLIENT_TYPE` in `base.ts` would switch to `{ name: 'lemmy', baseUrl: '/api/v3' }`. But the `client()` factory in `client.svelte.ts` always creates a `ThreadlightClient` on line 81:

```typescript
const Client = ThreadlightClient
return new Client(instanceToURL(instanceURL), { ... })
```

This means Photon is currently hard-coded to use ThreadlightClient. The adapter switching logic is not complete yet. The factory should read the client type and pick the right adapter class. That is something you will fix in Chapter 11.5 when you create a custom FerrisFeed adapter.

### Watch Out

The adapter pattern depends on the `BaseClient` interface staying stable. If the Photon developers add a new abstract method to `BaseClient`, every adapter must implement it. If they change a method's return type, every adapter must update its mapping. This is the cost of the abstraction -- when the interface changes, all implementations change.

The mapping functions are the most error-prone part of the adapter. A single field name mismatch (like `username` instead of `name`) can cause a component to show blank data. Always test your adapter against real backend responses.

---

## Chapter 11.2: Setting Up the Frontend (.env, PUBLIC_INSTANCE_URL, PUBLIC_INSTANCE_TYPE)

### The Goal

By the end of this chapter, you will configure Photon to point at your FerrisFeed backend. You will create a `.env` file with the correct environment variables, understand how each variable controls the frontend's behavior, and verify that the frontend can reach your backend's health endpoint.

### The Environment Variables

Photon reads its configuration from environment variables at build time and runtime. SvelteKit's `$env/dynamic/public` module makes these values available in both server-side and client-side code. The three variables that control the backend connection are:

**PUBLIC_INSTANCE_URL**: The base URL of your backend server. This is where Photon sends all API requests. During development, this is `http://localhost:8080`. In production, it is your server's domain name like `https://ferrisfeed.example.com`.

**PUBLIC_INSTANCE_TYPE**: The type of backend server. Photon uses this to select the API path prefix and the adapter behavior. The valid values are `'threadlight'`, `'piefedalpha'`, or `'lemmy'`. For FerrisFeed, you will use `'threadlight'` because your backend API structure is closest to Threadlight's.

**PUBLIC_LOCK_TO_INSTANCE**: A boolean flag (`'true'` or `'false'`) that controls whether users can switch to a different instance in the UI. When set to `'true'`, the frontend uses `PUBLIC_INSTANCE_URL` as the only allowed instance and hides the instance switcher. For a self-hosted setup, set this to `'true'`.

There are two additional variables that affect SSR behavior:

**PUBLIC_INTERNAL_INSTANCE**: The internal URL used during server-side rendering. When the SvelteKit server renders pages on the backend, it needs to reach the API. If your API is on the same machine, this can be `http://localhost:8080`. If not, set it to the same value as `PUBLIC_INSTANCE_URL`.

**PUBLIC_MIGRATE_COOKIE**: A feature flag for migrating old cookie-based sessions to the new JWT-based profile system. Set this to `'true'` if you are migrating from an older Photon version. Otherwise, leave it unset.

### Red Phase - The Failing Test

Run this command to create a test environment file and try to build the frontend:

```bash
cd ~/code/js/photon
cat > .env << 'EOF'
PUBLIC_INSTANCE_URL=http://localhost:8080
PUBLIC_INSTANCE_TYPE=threadlight
PUBLIC_LOCK_TO_INSTANCE=true
EOF
npx vite build 2>&1 | tail -20
```

You will see a successful build because the environment variables are valid. But now check whether the frontend can actually reach the backend:

```bash
# Start the backend
cd /path/to/FerrisFeed/backend && cargo run &
sleep 2

# Verify the backend is running
curl -s http://localhost:8080/api/health

# Now start the Photon dev server
cd ~/code/js/photon
PUBLIC_INSTANCE_URL=http://localhost:8080 PUBLIC_INSTANCE_TYPE=threadlight npx vite dev --port 5173 &
sleep 2
curl -s http://localhost:5173/ | head -10
```

The Photon dev server starts and serves HTML. But when you try to load the frontend in a browser, it attempts to call `/api/v1/site` on your backend. If the adapter is not configured correctly, the call fails and the page shows an error.

The failing test is that the frontend starts, but the API calls fail because the adapter's base path (`/api/v1`) does not match any of your backend's routes. Your backend serves routes under `/api/`, not `/api/v1/`. The `PUBLIC_INSTANCE_TYPE` set to `'threadlight'` causes the client to use `{ baseUrl: '/api/v1' }`, which means every fetch goes to `http://localhost:8080/api/v1/posts`, but your backend serves at `http://localhost:8080/api/posts`.

### Tips and Hints

The `DEFAULT_CLIENT_TYPE` in `base.ts` decides the `baseUrl` based on `PUBLIC_INSTANCE_TYPE`:

```typescript
export const DEFAULT_CLIENT_TYPE: ClientType =
  env.PUBLIC_INSTANCE_TYPE == 'piefedalpha'
    ? { name: 'piefed', baseUrl: '/api/alpha' }
    : env.PUBLIC_INSTANCE_TYPE == 'threadlight'
      ? { name: 'threadlight', baseUrl: '/api/v1' }
      : { name: 'lemmy', baseUrl: '/api/v3' }
```

The `baseUrl` is a path prefix that gets appended to the instance URL. If your instance URL is `http://localhost:8080` and the baseUrl is `/api/v1`, the full URL for posts becomes `http://localhost:8080/api/v1/posts`.

Your FerrisFeed backend serves posts at `/api/posts`. There is a mismatch. You have two options:

1. **Change the backend**: Add a `/api/v1/` prefix to all your routes so they match Threadlight's expected paths.
2. **Change the adapter**: Modify the `ThreadlightClient` to use `/api` instead of `/api/v1`.

For this book, you will change the adapter because it is less invasive. You do not want to rewrite your backend route structure. The adapter is the translation layer -- it should match your backend, not the other way around.

Another important detail: the `instance.svelte.ts` file has a function `getDefaultInstance()` that reads environment variables:

```typescript
const getDefaultInstance = (): string => {
  if (browser) {
    return env.PUBLIC_INSTANCE_URL || 'lemdro.id'
  } else {
    return (
      env.PUBLIC_INTERNAL_INSTANCE || env.PUBLIC_INSTANCE_URL || 'lemdro.id'
    )
  }
}
```

Notice the fallback to `'lemdro.id'`. If you forget to set `PUBLIC_INSTANCE_URL`, Photon will try to connect to `lemdro.id` (a real Lemmy instance) instead of your local backend. Always set the environment variable.

### Your Turn

Open `~/code/js/photon/.env` in your editor. Add these three lines:

```
PUBLIC_INSTANCE_URL=http://localhost:8080
PUBLIC_INSTANCE_TYPE=threadlight
PUBLIC_LOCK_TO_INSTANCE=true
```

Save the file. Now start the Photon dev server with the correct environment:

```bash
cd ~/code/js/photon
npx vite dev
```

Open your browser to `http://localhost:5173`. You will see an error page or a blank screen. Open the browser's developer console (F12) and look at the Network tab. You will see requests failing to `http://localhost:8080/api/v1/site` or similar paths.

Now look at which environment variables SvelteKit actually exposes. Open `src/lib/app/instance.svelte.ts` again. The `LINKED_INSTANCE_URL` constant uses `env.PUBLIC_LOCK_TO_INSTANCE`. If this value is `'true'`, the frontend locks to the `PUBLIC_INSTANCE_URL` and prevents users from changing it. This is the correct behavior for a self-hosted setup.

### Green Phase - One Solution

The fix for the path mismatch is in the `DEFAULT_CLIENT_TYPE` and the adapter. You will modify the client type so that the API prefix matches your backend's routes.

Open `~/code/js/photon/src/lib/api/base.ts`. Change the DEFAULT_CLIENT_TYPE for threadlight to use `/api` instead of `/api/v1`:

```typescript
export const DEFAULT_CLIENT_TYPE: ClientType =
  env.PUBLIC_INSTANCE_TYPE == 'piefedalpha'
    ? {
        name: 'piefed',
        baseUrl: '/api/alpha',
      }
    : env.PUBLIC_INSTANCE_TYPE == 'threadlight'
      ? {
          name: 'threadlight',
          baseUrl: '/api',
        }
      : {
          name: 'lemmy',
          baseUrl: '/api/v3',
        }
```

Now open `~/code/js/photon/src/lib/api/threadlight/adapter.ts`. Find the `API` constant on line 9:

```typescript
const API = '/api/v1'
```

Change it to:

```typescript
const API = '/api'
```

This changes the base path for all API calls made by the ThreadlightClient. Every request now goes to `/api/posts` instead of `/api/v1/posts`.

But wait -- the `type` property of the ThreadlightClient still says the base URL is `/api/v1`:

```typescript
type: ClientType = { name: 'threadlight' as const, baseUrl: '/api/v1' }
```

This property is used by other parts of the application to know which API prefix to use. Change it to match:

```typescript
type: ClientType = { name: 'threadlight' as const, baseUrl: '/api' }
```

Now restart the Photon dev server. You will see fewer 404 errors. The frontend is now pointing at your backend's actual routes.

But there is still a problem. The adapter's `mapPost` function expects fields like `p.title`, `p.body`, `p.author_id`, and `p.created_at`. Your FerrisFeed backend might use different field names. For example, your backend might return `title` for the title but the adapter looks at `p.title` -- that should match. But if your backend uses `content` instead of `body`, the mapping breaks.

This is the point of the adapter. You will fix the mapping functions in the next chapter.

### Verify It Works

With the environment variables set correctly and the API path fixed, the frontend can at least reach your backend. Run this verification:

```bash
# Backend running
curl -s http://localhost:8080/api/posts

# Frontend's adapter now uses the same path
curl -s http://localhost:8080/api/posts | python3 -c "
import json, sys
data = json.load(sys.stdin)
print(f'Found {len(data.get(\"posts\", []))} posts')
if data.get('posts'):
    print(f'First post title: {data[\"posts\"][0].get(\"title\")}')
"
```

The data pipeline works up to the HTTP layer. The remaining work is in the mapping functions.

### Watch Out

The `.env` file is loaded at build time and runtime by Vite and SvelteKit. If you change `.env`, you must restart the dev server. Live reload does not pick up environment variable changes.

Never commit the `.env` file to version control if it contains secrets or local paths. Add it to `.gitignore`. Use `.env.example` as a template instead.

The `PUBLIC_` prefix is mandatory for environment variables that need to be accessible in client-side code. SvelteKit's `$env/dynamic/public` module only exposes variables that start with `PUBLIC_`. If you name a variable `INSTANCE_URL` without the prefix, it will not be available in the browser.

---

## Chapter 11.3: The BaseClient Abstract Class and Client Types

### The Goal

By the end of this chapter, you will understand every part of the `BaseClient` abstract class in `base.ts`. You will know what each abstract method does, how the `ClientType` discriminated union works, how the `fetchInfo` static method auto-detects backend type, and how the health endpoint response maps to Photon's `GetSiteResponse` type.

### The BaseClient Class

Open `~/code/js/photon/src/lib/api/base.ts`. The file is 299 lines. It defines three things:

1. The `ClientType` discriminated union type.
2. The `DEFAULT_CLIENT_TYPE` constant.
3. The `BaseClient` abstract class with its abstract methods.

Here is the `ClientType` type:

```typescript
export type ClientType =
  | { name: 'lemmy'; baseUrl: '/api/v3' }
  | { name: 'piefed'; baseUrl: '/api/alpha' }
  | { name: 'threadlight'; baseUrl: '/api/v1' }
```

Each variant has a `name` that identifies the backend type and a `baseUrl` that specifies the API prefix. This is a discriminated union -- the `name` field is a literal string type that TypeScript can narrow on. When you check `clientType.name === 'threadlight'`, TypeScript knows the `baseUrl` is `'/api/v1'`.

The `DEFAULT_CLIENT_TYPE` constant reads the `PUBLIC_INSTANCE_TYPE` environment variable and returns the matching `ClientType`. If the variable is unset or set to an unexpected value, it defaults to Lemmy.

Now look at the `BaseClient` class. It has:

- An abstract `type` property that every adapter must implement. This tells other parts of the application which backend type is in use.
- A static `constants` object with password length requirements. Each adapter provides its own implementation.
- A static `fetchInfo` method that tries to auto-detect the backend type by fetching `/nodeinfo/2.1` from the server and inspecting the `software.name` field.
- 87 abstract methods representing every API call the frontend can make.

Yes, 87 abstract methods. They cover everything from basic CRUD (`getPost`, `createPost`, `editPost`, `deletePost`) to admin functions (`purgePerson`, `purgeCommunity`, `addAdmin`) to optional features marked with `?` (`setFlair?`, `getFeeds?`, `voteOnPoll?`).

Here is a quick categorization of the abstract methods:

**Site and system (5 methods):** `getSite`, `editSite`, `getSiteMetadata`, `getFederatedInstances`, `blockInstance`

**Authentication (4 methods):** `login`, `register`, `logout`, `getCaptcha`

**Account management (11 methods):** `deleteAccount`, `passwordReset`, `passwordChangeAfterReset`, `changePassword`, `saveUserSettings`, `verifyEmail`, `generateTotpSecret`, `updateTotp`, `listLogins`, `getReportCount`, `getUnreadCount`

**User/profile (8 methods):** `getPersonDetails`, `getPersonMentions`, `markPersonMentionAsRead`, `getReplies`, `banPerson`, `getBannedPersons`, `blockPerson`, `setFlair?`

**Community (12 methods):** `createCommunity`, `getCommunity`, `editCommunity`, `listCommunities`, `followCommunity`, `blockCommunity`, `deleteCommunity`, `hideCommunity`, `removeCommunity`, `banFromCommunity`, `addModToCommunity`, `listMedia`

**Post (15 methods):** `createPost`, `getPost`, `editPost`, `deletePost`, `removePost`, `markPostAsRead`, `hidePost`, `lockPost`, `featurePost`, `getPosts`, `likePost`, `listPostLikes`, `savePost`, `createPostReport`, `listPostReports`

**Comment (12 methods):** `createComment`, `editComment`, `deleteComment`, `removeComment`, `likeComment`, `listCommentLikes`, `saveComment`, `distinguishComment`, `getComments`, `getComment`, `createCommentReport`, `resolveCommentReport`

**Private message (7 methods):** `getPrivateMessages`, `createPrivateMessage`, `editPrivateMessage`, `deletePrivateMessage`, `markPrivateMessageAsRead`, `createPrivateMessageReport`, `listPrivateMessageReports`

**Moderation (4 methods):** `resolvePostReport`, `resolveCommentReport`, `resolvePrivateMessageReport`, `getModlog`

**Admin (6 methods):** `addAdmin`, `getUnreadRegistrationApplicationCount`, `listRegistrationApplications`, `approveRegistrationApplication`, `purgePerson`, `purgeCommunity`, `purgePost`, `purgeComment`

**Optional extras (5 methods):** `getFeeds?`, `getTopics?`, `assignFlair?`, `voteOnPoll?`, `setNote?`

**Media (3 methods):** `uploadImage`, `deleteImage`, `listAllMedia`

**Misc (1 method):** `resolveObject`, `markAllAsRead`, `getRegistrationApplication`, `getPostReplies`

### The fetchInfo Static Method

The `fetchInfo` method is a clever piece of auto-detection. When Photon starts or when a user tries to connect to a new instance, the app can call `BaseClient.fetchInfo(instanceUrl)` to probe the server and determine its type:

```typescript
static async fetchInfo(
  base: string | URL,
): Promise<{ type: ClientType; version: string } | null> {
  try {
    const res = await fetch(new URL('/nodeinfo/2.1', base))
    if (!res.ok) return null
    const software: { name: string; version: string } = (await res.json()).software
    switch (software.name) {
      case 'threadlight':
        return { type: { baseUrl: '/api/v1', name: 'threadlight' }, version: software.version }
      case 'lemmy':
        return { type: { baseUrl: '/api/v3', name: 'lemmy' }, version: software.version }
      case 'piefed':
        return { type: { baseUrl: '/api/alpha', name: 'piefed' }, version: software.version }
      default:
        return null
    }
  } catch (err) {
    console.error(err)
    return null
  }
}
```

This method calls the standard NodeInfo endpoint (`.well-known/nodeinfo/2.1`) that many federated servers expose. The response includes a `software` object with `name` and `version` fields. Based on the `name`, the method returns the correct `ClientType` and `version`.

Your FerrisFeed backend does not have a NodeInfo endpoint yet. If you want auto-detection to work, you would need to add one. For now, you will set the client type explicitly via the `PUBLIC_INSTANCE_TYPE` environment variable, which is simpler.

### The NullableFnArg Utility Types

At the bottom of `base.ts`, there are two utility types:

```typescript
export type NullableFnArg<T, Fallback = never> = T extends (...args: infer A) => any ? A : Fallback
export type NullableFnReturn<T, Fallback = never> = T extends (...args: any[]) => infer A ? A : Fallback
```

These are type-level utilities that extract argument types and return types from function types. They are used in the Svelte components to handle methods that might not exist on all adapters (the optional methods with `?`). When a method might be undefined, these utilities help TypeScript infer the correct types without crashing.

### Red Phase - The Failing Test

Create a new test file to verify that the BaseClient structure matches your backend's capabilities:

```bash
cat > /tmp/test-baseclient.ts << 'TESTEOF'
import { BaseClient, DEFAULT_CLIENT_TYPE } from './src/lib/api/base'

// Test 1: DEFAULT_CLIENT_TYPE returns the correct type based on env
const type = DEFAULT_CLIENT_TYPE
console.log('Client type:', type.name)
console.log('Base URL:', type.baseUrl)

// Test 2: Verify the BaseClient has all required abstract methods
// This test compiles, so it passes the TypeScript check
console.log('BaseClient has getSite:', 'getSite' in BaseClient.prototype)

// Test 3: What methods does your backend NOT support?
// The adapter must implement all BaseClient methods.
// Your backend might not have purge, captcha, or TOTP endpoints.
// Those adapter methods should throw 501 Not Implemented.
console.log('Test passed: BaseClient interface understood')
TESTEOF
echo "Test written (not run - for illustration)"
```

The real failing test is that your adapter does not yet implement all 87+ abstract methods. If you create a `FerrisFeedClient` class that extends `BaseClient`, TypeScript will show compilation errors for every unimplemented method.

### Tips and Hints

You do not need to implement all 87 methods from scratch. Many of them can be stubs that throw a 501 Not Implemented error. Photon's components check for errors gracefully -- they show "Not available" or hide features entirely when a method throws.

The methods you should implement fully are the ones your FerrisFeed backend actually supports:

- **Essential:** `getSite`, `getPosts`, `getPost`, `createPost`, `deletePost`, `getCommunities`, `getCommunity`, `createCommunity`, `getComments`, `createComment`, `deleteComment`, `login`, `register`, `logout`, `getPersonDetails`, `search`
- **Nice to have:** `likePost`, `likeComment`, `savePost`, `followCommunity`, `saveUserSettings`, `uploadImage`, `getPrivateMessages`, `getReplies`, `markAllAsRead`
- **Admin:** `getModlog`, `banPerson`, `addAdmin`, `purgePerson` (if you have these endpoints)
- **Stubs (throw 501):** Everything else

The `BaseClient` uses abstract methods, not an interface. This means each concrete adapter class must `implement BaseClient` and provide every method. TypeScript's structural typing allows a class to satisfy the abstract class without using the `extends` keyword, as long as it has all the required properties and methods.

### Your Turn

Open `~/code/js/photon/src/lib/api/base.ts` in your editor. Go through the abstract methods one by one. For each method, ask yourself:

1. Does my FerrisFeed backend have a route for this?
2. What HTTP method does it use (GET, POST, PUT, DELETE)?
3. What path does it live at?
4. What parameters does it accept?
5. What does it return?

Write your answers on a piece of paper or in a comment in the file. This exercise will help you design your adapter.

For example, for `getPosts(form: GetPosts): Promise<GetPostsResponse>`:

- Backend route: `GET /api/posts`
- Parameters: `page`, `limit`, `community_name`, `sort`, `type_`
- Response: `{ posts: PostView[] }`
- Your backend's response: `{ posts: [{ id, title, body, author_id, ... }] }`

Do this analysis for the 20 most important methods. You will use this information in Chapter 11.5 when you create the FerrisFeed adapter.

### Green Phase - One Solution

Here is a completed analysis for the five most important methods. Use this as a template for the rest.

**getSite**
- Backend: `GET /api/health` or `GET /api/site`
- Returns: `{ status, version, name }` or site configuration
- Adapter maps to: `GetSiteResponse` with `site_view.site.name`, `site_view.site.sidebar`, `admins`, `version`

**getPosts**
- Backend: `GET /api/posts?page=1&limit=20&community_name=test`
- Returns: `{ posts: [{ id, title, body, author_id, author, created_at, interaction_count, ... }] }`
- Adapter maps to: `GetPostsResponse` with `posts: PostView[]`

**getCommunity**
- Backend: `GET /api/communities/{name}` or `GET /api/communities/{id}`
- Returns: `{ id, name, slug, description, member_count, ... }`
- Adapter maps to: `CommunityView` with `community.id`, `community.name`, `community.title`, `community.description`

**login**
- Backend: `POST /api/auth/login` with `{ username_or_email, password }`
- Returns: `{ token: "...", user: { id, username, ... } }`
- Adapter maps to: `LoginResponse` with `jwt` and user data

**search**
- Backend: `GET /api/search?q=test`
- Returns: `{ posts: [...], communities: [...], users: [...], comments: [...] }`
- Adapter maps to: `SearchResponse` with categorized results

### Watch Out

The `BaseClient` abstract class uses the `Promise<>` return type for every method. But the actual HTTP calls are async. If your backend endpoint blocks or returns an error, the Promise rejects and the adapter throws an error. Photon's error handling in `customFetch` (in `client.svelte.ts`) converts non-OK responses into SvelteKit errors, which show an error page. You may want to soften this behavior for your adapter by catching errors and returning partial data or fallback values, like the ThreadlightClient does in `getSite()`.

---

## Chapter 11.4: The ThreadlightClient Adapter (Mapping Backend Responses to Photon Format)

### The Goal

By the end of this chapter, you will understand how the ThreadlightClient adapter maps your backend's JSON responses into Photon's expected format. You will read the `mapPost`, `mapCommunity`, and `mapUser` functions line by line. You will test them against your actual backend responses and fix any field name mismatches.

### The Adapter File

Open `~/code/js/photon/src/lib/api/threadlight/adapter.ts`. This file is 769 lines long. It contains:

- The `apiFetch` helper function (lines 12-26): A generic fetch wrapper that adds headers, handles errors, and parses JSON.
- The `mapPost` function (lines 31-85): Converts a raw post object from the backend into Photon's `PostView` format.
- The `mapUser` function (lines 87-115): Converts a raw user object into Photon's `PersonView` format.
- The `mapCommunity` function (lines 117-152): Converts a raw community object into Photon's `CommunityView` format.
- The `ThreadlightClient` class (lines 156-769): The full adapter implementation with all 87+ methods.

### The mapPost Function

Here is the `mapPost` function with its full structure:

```typescript
function mapPost(p: any): any {
  return {
    post: {
      id: p.id,
      name: p.title,
      body: p.body || p.content_warning || '',
      creator_id: p.author_id,
      community_id: p.community_id || 0,
      published: p.created_at || new Date().toISOString(),
      updated: p.updated_at,
      deleted: p.is_deleted || false,
      locked: p.locked || false,
      nsfw: p.is_nsfw || false,
      embed_title: '',
      embed_description: '',
      thumbnail_url: '',
      ap_id: '',
      local: true,
      featured_community: p.sticky || false,
      featured_local: p.sticky || false,
      language_id: 0,
    },
    creator: p.author ? {
      id: p.author.id,
      name: p.author.username,
      display_name: p.author.display_name || p.author.username,
      avatar: p.author.avatar_url,
      actor_id: '',
      local: true,
    } : undefined,
    community: p.community ? {
      id: p.community.id,
      name: p.community.name,
      title: p.community.name,
      slug: p.community.slug,
      actor_id: '',
      local: true,
      icon: '',
      removed: false,
      deleted: false,
      nsfw: false,
    } : undefined,
    my_vote: p.user_vote || p.vote || 0,
    counts: {
      id: p.id,
      post_id: p.id,
      comments: p.interaction_count || 0,
      score: p.cumulative_interactions || 0,
      upvotes: (p.cumulative_interactions || 0) > 0 ? p.cumulative_interactions : 0,
      downvotes: 0,
      hot_rank: 0,
      published: p.created_at || '',
    },
  }
}
```

This function takes one argument `p` -- a raw post object from the backend -- and returns an object shaped like Photon's `PostView` type. Every field in Photon's `PostView` has a default value. Even if the backend returns a minimal post object, the mapping function fills in sensible defaults.

Let us trace the mapping for each important field:

**Post fields:**
- `p.id` -> `post.id`: The post's unique identifier. Both systems use `id`.
- `p.title` -> `post.name`: Photon calls the title `name`. Your backend probably calls it `title`. The mapping handles this.
- `p.body` -> `post.body`: The post content. Falls back to `content_warning` if body is absent.
- `p.author_id` -> `post.creator_id`: The author's user ID.
- `p.community_id` -> `post.community_id`: The community ID. Defaults to 0 if missing.
- `p.created_at` -> `post.published`: The creation timestamp. Falls back to current time.
- `p.is_deleted` -> `post.deleted`: Boolean deletion flag.
- `p.sticky` -> `post.featured_community`: Whether the post is pinned.

**Creator fields (nested author object):**
- `p.author.id` -> `creator.id`: The author's user ID.
- `p.author.username` -> `creator.name`: The username. If the author object is missing, `creator` is `undefined`. Photon's components handle a missing creator gracefully.

**Community fields (nested community object):**
- `p.community.id` -> `community.id`: The community ID.
- `p.community.name` -> `community.name, community.title`: Both fields set from the same value.
- `p.community.slug` -> `community.slug`: URL-friendly community identifier.

**Vote and count fields:**
- `p.user_vote || p.vote` -> `my_vote`: The current user's vote on this post. 1 = upvote, -1 = downvote, 0 = no vote.
- `p.interaction_count` -> `counts.comments`: Number of comments.
- `p.cumulative_interactions` -> `counts.score, counts.upvotes`: The total score. All upvotes are placed in `upvotes`; `downvotes` is hard-coded to 0 for simplicity.

### The mapCommunity Function

```typescript
function mapCommunity(c: any): any {
  return {
    community: {
      id: c.id,
      name: c.slug || c.name,
      title: c.name || c.slug,
      description: c.description || '',
      slug: c.slug || c.name?.toLowerCase().replace(/\s+/g, '-'),
      actor_id: '',
      local: true,
      icon: '',
      banner: '',
      hidden: false,
      posting_restricted_to_mods: c.curator_lock || false,
      published: c.created_at || new Date().toISOString(),
      updated: c.updated_at,
      removed: false,
      deleted: false,
      nsfw: false,
      instance_id: 0,
    },
    subscribed: 'false' as const,
    blocked: false,
    counts: {
      id: c.id,
      community_id: c.id,
      subscribers: c.member_count || 0,
      posts: 0,
      comments: 0,
      published: c.created_at || '',
      users_active_day: 0,
      users_active_week: 0,
      users_active_month: 0,
    },
  }
}
```

Notice the pattern: `c.slug || c.name` for the `name` field. This prefers the URL-friendly slug but falls back to the display name. The `c.name || c.slug` pattern for `title` does the reverse. The mapping is designed to work with backends that might only provide one of the two fields.

The `subscribed` field is hard-coded to `'false'` because the adapter does not implement subscription tracking. Photon's components use this to show a "Subscribe" button. If you want subscription to work, you would need to track the user's subscription status in the backend response and map it here.

### The mapUser Function

```typescript
function mapUser(u: any): any {
  return {
    person: {
      id: u.id,
      name: u.username,
      display_name: u.display_name || u.username,
      bio: u.bio || '',
      avatar: u.avatar_url || '',
      banner: u.banner_url || '',
      published: u.created_at,
      actor_id: '',
      local: u.is_local !== false,
      deleted: !u.is_active,
      admin: false,
      matrix_user_id: '',
      bot_account: false,
      ban_expires: '',
      instance_id: 0,
    },
    counts: {
      id: u.id,
      person_id: u.id,
      post_count: u.post_count || 0,
      post_score: u.reputation || 0,
      comment_count: u.comment_count || 0,
      comment_score: 0,
    },
  }
}
```

The user mapping converts a raw user object into Photon's `PersonView` format. The `name` field maps from `u.username`. The display name falls back to the username if absent. The `local` field defaults to `true` unless `u.is_local` is explicitly `false`.

### The apiFetch Helper

```typescript
async function apiFetch<T>(
  fetchFn: FetchFn,
  path: string,
  options: RequestInit = {},
  jwt?: string
): Promise<T> {
  const headers: Record<string, string> = { 'Content-Type': 'application/json' }
  if (jwt) headers['Authorization'] = `Bearer ${jwt}`
  const res = await fetchFn(`${API}${path}`, {
    ...options,
    headers: { ...headers, ...(options.headers as Record<string, string> || {}) },
  })
  if (!res.ok) {
    const body = await res.text().catch(() => res.statusText)
    if (res.status === 401) try { localStorage.removeItem('jwt') } catch {}
    error(res.status, body)
  }
  if (res.status === 204) return {} as T
  return res.json() as Promise<T>
}
```

This helper wraps every API call. It:

1. Sets the `Content-Type` header to `application/json`.
2. Adds the JWT Bearer token if the user is authenticated.
3. Calls `fetchFn` (which may be the browser's default `fetch` or a custom function from `client.svelte.ts`).
4. If the response is not OK (status outside 200-299), it extracts the error body, clears the JWT from localStorage if the status is 401 (Unauthorized), and throws a SvelteKit error.
5. If the response is 204 No Content, it returns an empty object.
6. Otherwise, it parses the response as JSON and returns it.

### Red Phase - The Failing Test

Now run the actual test against your backend. First, make sure your backend is running:

```bash
cd /path/to/FerrisFeed/backend && cargo run &
sleep 2
```

Now fetch a real post from your backend and compare it with the adapter's expectations:

```bash
# Fetch one post from the backend
curl -s http://localhost:8080/api/posts?limit=1 | python3 -c "
import json, sys
data = json.load(sys.stdin)
posts = data.get('posts', [])
if posts:
    p = posts[0]
    print('Backend fields:', list(p.keys()))
    print('Has title?', 'title' in p)
    print('Has body?', 'body' in p)
    print('Has author_id?', 'author_id' in p)
    print('Has created_at?', 'created_at' in p)
    print('Has id?', 'id' in p)
else:
    print('No posts found')
"
```

Now look at what `mapPost` expects. It accesses:
- `p.id` -- does your backend return `id`?
- `p.title` -- does your backend return `title`?
- `p.body` -- does your backend return `body` or `content`?
- `p.author_id` -- does your backend return `author_id` or `author.id` or `user_id`?
- `p.created_at` -- does your backend return `created_at` or `published`?
- `p.author` -- does your backend embed an author object?

If any of these fields are missing or named differently, the adapter produces empty values.

The failing test is: the adapter's field names do not match your backend's field names.

### Tips and Hints

When mapping fields between your backend and Photon, keep a translation table. Here is a template:

| Backend field | Adapter field | Photon type |
|---|---|---|
| `id` | `p.id` | `post.id` |
| `title` | `p.title` | `post.name` |
| `body`/`content` | `p.body` | `post.body` |
| `author_id` | `p.author_id` | `post.creator_id` |
| `community_id` | `p.community_id` | `post.community_id` |
| `created_at` | `p.created_at` | `post.published` |
| `is_deleted` | `p.is_deleted` | `post.deleted` |

For embedded objects like the author, check if your backend includes them. If your backend returns:

```json
{
  "id": "abc123",
  "title": "Hello",
  "author": {
    "id": "user1",
    "username": "ferris"
  }
}
```

Then `p.author` is available and the adapter can map it. If your backend returns only `author_id` without the embedded object, the `creator` field in the adapter output will be `undefined`. Photon's components can handle that, but the post view will show a placeholder instead of the author's name.

### Your Turn

Open `~/code/js/photon/src/lib/api/threadlight/adapter.ts`. Go to the `mapPost` function. Edit the field accesses to match your backend's actual response format.

For example, if your backend uses `content` instead of `body`, change:

```typescript
body: p.body || p.content_warning || '',
```

to:

```typescript
body: p.content || p.body || p.content_warning || '',
```

If your backend embeds the author differently, adjust the mapping:

```typescript
creator: p.author ? {
  id: p.author.id,
  name: p.author.username || p.author.name,
  display_name: p.author.display_name || p.author.username || p.author.name,
  avatar: p.author.avatar_url || p.author.avatar || '',
  ...
} : undefined,
```

Do the same for `mapCommunity` and `mapUser`. Check each field access against your backend's actual JSON.

### Green Phase - One Solution

Here is a complete, working version of `mapPost` that handles both your FerrisFeed backend and the original Threadlight format:

```typescript
function mapPost(p: any): any {
  return {
    post: {
      id: p.id,
      name: p.title || p.name || '',
      body: p.body || p.content || p.content_warning || '',
      creator_id: p.author_id || p.creator_id || p.author?.id || 0,
      community_id: p.community_id || p.community?.id || 0,
      published: p.created_at || p.published || new Date().toISOString(),
      updated: p.updated_at || p.updated || null,
      deleted: p.is_deleted || p.deleted || false,
      locked: p.locked || false,
      nsfw: p.is_nsfw || p.nsfw || false,
      embed_title: p.embed_title || '',
      embed_description: p.embed_description || '',
      thumbnail_url: p.thumbnail_url || '',
      ap_id: p.ap_id || '',
      local: p.local !== false,
      featured_community: p.sticky || p.featured_community || false,
      featured_local: p.sticky || p.featured_local || false,
      language_id: p.language_id || 0,
    },
    creator: (p.author || p.creator) ? {
      id: (p.author || p.creator).id || 0,
      name: (p.author || p.creator).username || (p.author || p.creator).name || '',
      display_name: (p.author || p.creator).display_name
        || (p.author || p.creator).username
        || (p.author || p.creator).name
        || '',
      avatar: (p.author || p.creator).avatar_url || (p.author || p.creator).avatar || '',
      actor_id: (p.author || p.creator).actor_id || '',
      local: (p.author || p.creator).local !== false,
    } : undefined,
    community: p.community ? {
      id: p.community.id || 0,
      name: p.community.name || p.community.slug || '',
      title: p.community.title || p.community.name || p.community.slug || '',
      slug: p.community.slug || p.community.name?.toLowerCase().replace(/\s+/g, '-') || '',
      actor_id: p.community.actor_id || '',
      local: p.community.local !== false,
      icon: p.community.icon || '',
      removed: p.community.removed || false,
      deleted: p.community.deleted || false,
      nsfw: p.community.nsfw || false,
    } : undefined,
    my_vote: p.user_vote ?? p.vote ?? 0,
    counts: {
      id: p.id || 0,
      post_id: p.id || 0,
      comments: p.comment_count ?? p.interaction_count ?? 0,
      score: p.score ?? p.cumulative_interactions ?? 0,
      upvotes: (p.score ?? p.cumulative_interactions ?? 0) > 0
        ? (p.score ?? p.cumulative_interactions ?? 0)
        : 0,
      downvotes: (p.score ?? 0) < 0 ? Math.abs(p.score ?? 0) : 0,
      hot_rank: p.hot_rank || 0,
      published: p.created_at || p.published || '',
    },
  }
}
```

This version uses fallback chains (`||`) for every field. It checks multiple possible field names (`p.body || p.content`), handles both embedded and flat author objects, and provides sensible defaults for missing data.

### Verify the Mapping

Create a test file to verify your mapping against real backend data:

```bash
cd ~/code/js/photon
cat > /tmp/test_mapping.mjs << 'EOF'
// Simulate the mapPost function from adapter.ts
function mapPost(p) {
  return {
    post: {
      id: p.id,
      name: p.title || p.name || '',
      body: p.body || p.content || '',
      creator_id: p.author_id || p.creator_id || 0,
      community_id: p.community_id || 0,
      published: p.created_at || new Date().toISOString(),
    },
    creator: p.author ? {
      id: p.author.id,
      name: p.author.username,
      display_name: p.author.display_name || p.author.username,
      avatar: p.author.avatar_url || '',
    } : undefined,
    my_vote: p.user_vote ?? p.vote ?? 0,
    counts: {
      comments: p.interaction_count || p.comment_count || 0,
      score: p.cumulative_interactions || p.score || 0,
      upvotes: (p.cumulative_interactions || p.score || 0) > 0 ? (p.cumulative_interactions || p.score || 0) : 0,
      downvotes: 0,
    },
  }
}

// Test with a sample backend response
const backendPost = {
  id: "post-123",
  title: "My First Post",
  content: "This is the post body from FerrisFeed!",
  author_id: "user-456",
  community_id: "comm-789",
  created_at: "2025-06-15T10:00:00Z",
  author: {
    id: "user-456",
    username: "ferris",
    display_name: "Ferris the Crab"
  },
  comment_count: 5,
  score: 42
}

const mapped = mapPost(backendPost)
console.log('Post name:', mapped.post.name)
console.log('Post body:', mapped.post.body)
console.log('Creator name:', mapped.creator?.name)
console.log('Score:', mapped.counts.score)
console.log('Comments:', mapped.counts.comments)
console.log('Mapping OK:', mapped.post.name === 'My First Post')
EOF
node /tmp/test_mapping.mjs
```

You should see the mapped fields printed correctly.

### Watch Out

The mapping functions use `any` types extensively. This means TypeScript will not catch field name mistakes at compile time. You will only discover mismatches when you open the frontend in a browser and see blank fields or error messages. Always test your adapter against real backend data, either with unit tests or by running the frontend and checking the UI.

---

## Chapter 11.5: Creating a Custom FerrisFeed Adapter

### The Goal

By the end of this chapter, you will create a new adapter class called `FerrisFeedClient` that implements the `BaseClient` interface. You will write mapping functions tailored to your backend's JSON format, implement the most important API methods, and stub the rest with 501 errors. You will also update the `client()` factory function to use your new adapter when the instance type is set to `'ferrisfeed'`.

### Why a Custom Adapter?

You could keep using the ThreadlightClient adapter. The changes you made in Chapter 11.4 (adding fallback field names) make it flexible enough to handle many backend formats. But a custom adapter has advantages:

1. **Clean field names**: You do not need fallback chains. You map directly from your backend's exact field names. The code is simpler and easier to read.

2. **Your backend's personality**: Your adapter can handle FerrisFeed-specific features like credits, circles, and leaderboards that the generic ThreadlightClient does not support.

3. **No fragile dependencies**: If the ThreadlightClient changes in a future Photon update, your adapter will not break. You control your own mapping code.

4. **Better error messages**: Your adapter can throw errors that reference your backend's actual error format, making debugging easier.

5. **It is a learning experience**: Writing an adapter from scratch teaches you how the whole frontend-backend pipeline works.

### The Adapter Structure

Create a new file at `~/code/js/photon/src/lib/api/ferrisfeed/adapter.ts`. Your adapter will follow the same pattern as the ThreadlightClient:

- An `API` constant for the base path.
- An `apiFetch` helper.
- Mapping functions (`mapPost`, `mapCommunity`, `mapUser`, `mapComment`).
- The `FerrisFeedClient` class implementing `BaseClient`.

### Red Phase - The Failing Test

Run this command to verify that no FerrisFeed adapter exists yet:

```bash
ls -la ~/code/js/photon/src/lib/api/ferrisfeed/ 2>&1 || echo "Directory does not exist"
```

The directory does not exist. That is the failing test -- there is no adapter for your backend.

Now create the directory:

```bash
mkdir -p ~/code/js/photon/src/lib/api/ferrisfeed
```

Now write a minimal adapter file that extends BaseClient. Even if it is incomplete, the TypeScript compiler will tell you exactly which methods you need to implement.

### Tips and Hints

Here is a checklist for creating your adapter:

1. Create the mapping functions first. They are pure functions that take backend JSON and return Photon-shaped objects. Test them with sample data.

2. Create the adapter class. Start with the essential methods (getSite, getPosts, getPost, createPost, login, register, getCommunity, getComments, search). Add stubs for everything else.

3. For stubs, use this pattern:
```typescript
async someMethod(_form: any): Promise<any> {
  throw error(501, 'Not implemented in FerrisFeed adapter')
}
```

4. For methods that should return empty data instead of throwing, use:
```typescript
async someMethod(_form: any): Promise<any> {
  return { items: [] }
}
```

5. Test each method as you implement it. Use the Vitest pattern from `adapter.test.ts` as a template.

6. Register your adapter in the `client()` factory function and in `DEFAULT_CLIENT_TYPE`.

Your backend routes are all under `/api/`. Your adapter will use `API = '/api'` as the base path. The apiFetch helper will combine it with the specific endpoint path.

### Your Turn

Create the file `~/code/js/photon/src/lib/api/ferrisfeed/adapter.ts`. Start with the skeleton:

```typescript
// FerrisFeed API adapter for Photon
// Maps FerrisFeed backend responses to Photon's expected format
import { error } from '@sveltejs/kit'
import type { BaseClient, ClientType } from '../base'

const API = '/api'
type FetchFn = (input: RequestInfo | URL, init?: RequestInit | undefined) => Promise<Response>

async function apiFetch<T>(
  fetchFn: FetchFn,
  path: string,
  options: RequestInit = {},
  jwt?: string
): Promise<T> {
  const headers: Record<string, string> = { 'Content-Type': 'application/json' }
  if (jwt) headers['Authorization'] = `Bearer ${jwt}`
  const res = await fetchFn(`${API}${path}`, {
    ...options,
    headers: { ...headers, ...(options.headers as Record<string, string> || {}) },
  })
  if (!res.ok) {
    const body = await res.text().catch(() => res.statusText)
    if (res.status === 401) try { localStorage.removeItem('jwt') } catch {}
    error(res.status, body)
  }
  if (res.status === 204) return {} as T
  return res.json() as Promise<T>
}
```

Now implement the mapping functions. Look at your backend's actual response format and map each field:

```typescript
function mapPost(p: any): any {
  return {
    post: {
      id: p.id,
      name: p.title,
      body: p.body || '',
      creator_id: p.author_id,
      community_id: p.community_id || 0,
      published: p.created_at,
      updated: p.updated_at,
      deleted: p.is_deleted || false,
      locked: p.locked || false,
      nsfw: p.is_nsfw || false,
      embed_title: '',
      embed_description: '',
      thumbnail_url: '',
      ap_id: p.ap_id || '',
      local: true,
      featured_community: p.sticky || false,
      featured_local: p.sticky || false,
      language_id: 0,
    },
    creator: p.author ? {
      id: p.author.id,
      name: p.author.username,
      display_name: p.author.display_name || p.author.username,
      avatar: p.author.avatar_url || '',
      actor_id: '',
      local: true,
    } : {
      id: p.author_id || 0,
      name: 'unknown',
      display_name: 'Unknown',
      avatar: '',
      actor_id: '',
      local: true,
    },
    community: p.community ? {
      id: p.community.id,
      name: p.community.name,
      title: p.community.title || p.community.name,
      slug: p.community.slug,
      actor_id: '',
      local: true,
      icon: p.community.icon || '',
      removed: false,
      deleted: false,
      nsfw: false,
    } : undefined,
    my_vote: p.user_vote ?? 0,
    counts: {
      id: p.id,
      post_id: p.id,
      comments: p.comment_count ?? p.interaction_count ?? 0,
      score: p.score ?? p.cumulative_interactions ?? 0,
      upvotes: (p.score ?? 0) > 0 ? (p.score ?? 0) : 0,
      downvotes: (p.score ?? 0) < 0 ? Math.abs(p.score ?? 0) : 0,
      hot_rank: 0,
      published: p.created_at || '',
    },
  }
}
```

Write `mapCommunity`, `mapUser`, and `mapComment` following the same pattern. Use the ThreadlightClient's mapping functions as reference but simplify the fallback chains to match your backend's specific field names.

Now implement the adapter class. Start with the essential methods:

```typescript
export class FerrisFeedClient implements BaseClient {
  type: ClientType = { name: 'threadlight' as const, baseUrl: '/api' }
  static constants = { password: { minLength: 6, maxLength: 128 } }

  private fetchFn: FetchFn
  private headers: Record<string, string>

  constructor(_baseUrl: string, args: { fetchFunction: FetchFn; headers: Record<string, string> }) {
    this.fetchFn = args.fetchFunction
    this.headers = args.headers
  }

  private get jwt(): string | undefined {
    const h = this.headers['authorization'] || this.headers['Authorization']
    if (!h) return undefined
    return h.replace(/^Bearer\s+/i, '')
  }

  private api<T>(path: string, options: RequestInit = {}): Promise<T> {
    return apiFetch<T>(this.fetchFn, path, options, this.jwt)
  }

  // ── Site Info ──
  async getSite(): Promise<any> {
    const resp = await this.api<any>('/health')
    return {
      site_view: {
        site: {
          id: 1,
          name: 'FerrisFeed',
          sidebar: resp.description || 'A friendly Rust forum',
          published: new Date().toISOString(),
          updated: null, actor_id: '', instance_id: 1,
        },
        local_site_view: null, local_site_rate_limit: null,
        counts: null,
      },
      admins: [],
      version: resp.version || '1.0.0',
      my_user: null,
    }
  }

  // ── Auth ──
  async login(form: any): Promise<any> {
    const res = await this.api<any>('/auth/login', {
      method: 'POST',
      body: JSON.stringify({
        username_or_email: form.username_or_email,
        password: form.password,
      }),
    })
    return { jwt: res.token, ...mapUser(res.user || res) }
  }

  async register(form: any): Promise<any> {
    const res = await this.api<any>('/auth/register', {
      method: 'POST',
      body: JSON.stringify({
        username: form.username,
        email: form.email || '',
        password: form.password,
      }),
    })
    return { jwt: res.token, ...mapUser(res.user || res) }
  }

  async logout(): Promise<any> {
    await this.api('/auth/logout', { method: 'POST' })
    return { success: true }
  }

  // ── Posts ──
  async getPosts(form: any): Promise<any> {
    const params = new URLSearchParams()
    if (form?.page) params.set('page', String(form.page))
    if (form?.limit) params.set('limit', String(form.limit))
    if (form?.community_name) params.set('community_name', form.community_name)
    const qs = params.toString() ? `?${params.toString()}` : ''
    const data = await this.api<any>(`/posts${qs}`)
    return { posts: (data.posts || []).map(mapPost) }
  }

  async getPost(form: any): Promise<any> {
    const p = await this.api<any>(`/posts/${form.id}`)
    return mapPost(p)
  }

  async createPost(form: any): Promise<any> {
    const p = await this.api<any>('/posts', {
      method: 'POST',
      body: JSON.stringify({
        title: form.name,
        body: form.body || form.content || '',
        community_id: form.community_id,
        nsfw: form.nsfw || false,
      }),
    })
    return mapPost(p.post || p)
  }

  // Continue for all required BaseClient methods...
}
```

For each remaining abstract method, add a stub. There are many methods, so use a helper pattern or write them explicitly. The fastest approach is to copy the stubs from the ThreadlightClient and adapt the working methods to use your backend's routes.

### Green Phase - One Solution

After you implement all the methods, register your adapter in the factory function. Open `~/code/js/photon/src/lib/api/client.svelte.ts` and modify the `client()` function:

```typescript
import { FerrisFeedClient } from './ferrisfeed/adapter'

// In the client() function, replace the hard-coded ThreadlightClient:
const Client = clientType?.name === 'ferrisfeed'
  ? FerrisFeedClient
  : ThreadlightClient
```

Also add the new client type to `base.ts`:

```typescript
export type ClientType =
  | { name: 'lemmy'; baseUrl: '/api/v3' }
  | { name: 'piefed'; baseUrl: '/api/alpha' }
  | { name: 'threadlight'; baseUrl: '/api' }
  | { name: 'ferrisfeed'; baseUrl: '/api' }
```

Update `DEFAULT_CLIENT_TYPE` to handle the new type:

```typescript
export const DEFAULT_CLIENT_TYPE: ClientType =
  env.PUBLIC_INSTANCE_TYPE == 'ferrisfeed'
    ? { name: 'ferrisfeed', baseUrl: '/api' }
    : env.PUBLIC_INSTANCE_TYPE == 'piefedalpha'
      ? { name: 'piefed', baseUrl: '/api/alpha' }
      : env.PUBLIC_INSTANCE_TYPE == 'threadlight'
        ? { name: 'threadlight', baseUrl: '/api' }
        : { name: 'lemmy', baseUrl: '/api/v3' }
```

Now update your `.env` file to use the new type:

```
PUBLIC_INSTANCE_URL=http://localhost:8080
PUBLIC_INSTANCE_TYPE=ferrisfeed
PUBLIC_LOCK_TO_INSTANCE=true
```

Restart the dev server and check the browser. The frontend now uses your custom adapter.

### Verify It Works

Run the Photon build to check for TypeScript errors:

```bash
cd ~/code/js/photon
npx svelte-kit sync && npx svelte-check --tsconfig ./tsconfig.json 2>&1 | tail -30
```

If you see errors about unimplemented abstract methods, add stubs for those methods. If you see type errors in your mapping functions, fix the field names.

### Watch Out

Creating a full adapter is a lot of work. The ThreadlightClient has 769 lines and implements over 80 methods. Your FerrisFeed adapter will be similar in size. If you are short on time, you can keep using the modified ThreadlightClient with the flexible mapping functions from Chapter 11.4. The custom adapter is the ideal solution, but the pragmatic solution (using ThreadlightClient with minor modifications) works too.

---

## Chapter 11.6: Building and Serving the Frontend

### The Goal

By the end of this chapter, you will build the Photon frontend as a production bundle and serve it alongside your Rust backend. You will understand the three deployment modes (Node server, static SPA, and auto) and choose the right one for FerrisFeed.

### The SvelteKit Build Process

SvelteKit builds your frontend into a production-ready bundle. The build process:

1. Compiles Svelte components to JavaScript.
2. Bundles everything with Vite.
3. Applies the selected adapter (Node, static, Cloudflare, Bun).
4. Outputs the result to the `build/` directory.

The adapter determines what kind of output the build produces:

- **Node adapter** (`@sveltejs/adapter-node`): Produces a standalone Node.js server in `build/`. You run it with `node build/index.js`. The server handles both SSR (server-side rendering) and API proxying. This is the best choice for FerrisFeed because it gives you full SSR support and does not require a separate web server.

- **Static adapter** (`@sveltejs/adapter-static`): Produces a set of static HTML, CSS, and JS files in `build/`. You serve them with any web server (Nginx, Caddy, Apache). Static mode disables SSR -- every page is rendered in the browser. This is simpler but slower for initial page loads and bad for SEO.

- **Cloudflare adapter**: Produces a Cloudflare Workers bundle. Only relevant if you deploy on Cloudflare.

- **Bun adapter**: Produces a Bun server. Only relevant if you deploy with Bun.

- **Auto adapter**: Picks the right adapter based on the environment (Vercel, Netlify, Cloudflare Pages, etc.). Falls back to static if none detected.

For FerrisFeed, you will use the Node adapter because your backend is already running as a Rust Axum server, and you want the frontend to serve as a separate process that can be reverse-proxied alongside your backend.

### Red Phase - The Failing Test

Try building the frontend without the ADAPTER environment variable:

```bash
cd ~/code/js/photon
npx vite build 2>&1 | tail -20
```

The build succeeds because the default adapter is `auto()`, which works in most environments. But the output is a generic auto-adapter build, not a standalone Node server.

Now try building with the Node adapter explicitly:

```bash
ADAPTER=node npx vite build 2>&1 | tail -20
```

This also succeeds, but the output goes to the default build directory. Let us see what is in there:

```bash
ls -la build/ | head -20
```

You should see a `build/` directory with `index.js`, `handler.js`, and other server files. The failing test is that you do not know how to start the production server or how to make it talk to your backend.

### Tips and Hints

The `svelte.config.js` file controls which adapter is used:

```javascript
adapter:
  process.env.ADAPTER == 'static'
    ? staticAdapter({ fallback: 'index.html', precompress: false })
    : process.env.ADAPTER == 'node'
      ? node()
      : process.env.ADAPTER == 'bun'
        ? bun({ out: 'build', precompress: { brotli: true, gzip: true } })
        : process.env.CF_PAGES
          ? cloudflare()
          : auto(),
```

Set `ADAPTER=node` in your environment or in the `.env` file to force the Node adapter. You can also edit `svelte.config.js` to make `node()` the default, but that is not recommended because it breaks other deployment targets.

When you build with the Node adapter, the output in `build/` is a self-contained server. You start it with:

```bash
node build/index.js
```

The Node server listens on port 3000 by default. You can change the port with the `PORT` environment variable:

```bash
PORT=3001 node build/index.js
```

The server serves both the rendered HTML pages and the static assets (JavaScript, CSS, images). It also proxies API requests to your backend if configured. But for FerrisFeed, it is simpler to run the frontend server separately from the backend server and use environment variables to point the frontend at the backend.

### Your Turn

Build the frontend with the Node adapter:

```bash
cd ~/code/js/photon
ADAPTER=node npx vite build
```

The build output should end with something like:

```
✓ built in 15.2s
```

Now start the production server:

```bash
PORT=5173 node build/index.js &
sleep 2
curl -s http://localhost:5173/
```

You should see the HTML of Photon's homepage. It will probably be a loading state or error page because the API calls are failing (the backend is not running, or the adapter is not configured correctly).

Now start your backend alongside it:

```bash
cd /path/to/FerrisFeed/backend && cargo run &
```

Wait for the backend to start, then reload the frontend:

```bash
curl -s http://localhost:5173/ | head -20
```

The HTML should now contain the site data rendered by the server (SSR). You have a full-stack application running!

### Green Phase - One Solution

Here is a simple script to run both the backend and frontend together. Save it as `/path/to/FerrisFeed/start.sh`:

```bash
#!/bin/bash
# Start FerrisFeed backend
echo "Starting FerrisFeed backend on port 8080..."
cd /path/to/FerrisFeed/backend
cargo run &
BACKEND_PID=$!

# Wait for backend to be ready
echo "Waiting for backend..."
for i in {1..30}; do
  if curl -s http://localhost:8080/api/health > /dev/null 2>&1; then
    echo "Backend is ready!"
    break
  fi
  sleep 1
done

# Build and start Photon frontend
echo "Building Photon frontend..."
cd ~/code/js/photon
ADAPTER=node npx vite build

echo "Starting Photon on port 5173..."
PORT=5173 node build/index.js &
FRONTEND_PID=$!

echo ""
echo "FerrisFeed is running!"
echo "  Backend:  http://localhost:8080"
echo "  Frontend: http://localhost:5173"
echo ""
echo "Press Ctrl+C to stop both servers."

# Trap Ctrl+C and kill both
trap "kill $BACKEND_PID $FRONTEND_PID 2>/dev/null; exit" INT TERM
wait
```

Make it executable and run it:

```bash
chmod +x /path/to/FerrisFeed/start.sh
/path/to/FerrisFeed/start.sh
```

### Verify the Production Build

The production build should handle routing correctly. Photon uses SvelteKit's client-side routing, which means all navigation happens in the browser without full page reloads. The Node adapter handles both the initial server-side render and the fallback for client-side routes.

Test the routing:

```bash
# Open the frontend
curl -s http://localhost:5173/ | grep -o '<title>.*</title>'

# Check that static assets load
curl -s -o /dev/null -w "%{http_code}" http://localhost:5173/_app/version.json

# Check that the server handles unknown routes (for SPA fallback)
curl -s -o /dev/null -w "%{http_code}" http://localhost:5173/some/deep/route
```

All of these should return 200. The Node server handles everything.

### Watch Out

The Node adapter server does not proxy API requests to your backend by default. When Photon runs in the browser and makes API calls to `http://localhost:5173/api/...`, the Node server does not know where to forward them -- it only serves the frontend assets. To make API calls work, you have two options:

1. **Separate ports**: Run the frontend on port 5173 and the backend on port 8080. Set `PUBLIC_INSTANCE_URL=http://localhost:8080`. The browser makes API calls directly to the backend (cross-origin). You need CORS on the backend (covered in Chapter 11.8).

2. **Same port with proxy**: Run the frontend on port 8080 and configure it to proxy API calls to the backend. This requires a reverse proxy like Nginx or Caddy.

Option 1 is simpler for development. Option 2 is better for production because it avoids cross-origin requests. For now, use option 1 and enable CORS.

---

## Chapter 11.7: Integration Test: Frontend Talks to Backend

### The Goal

By the end of this chapter, you will write and run an integration test that starts both the backend and the frontend adapter, makes real API calls, and verifies the data flows correctly end-to-end. The test will use your adapter's mapping functions to verify that the output matches Photon's expected format.

### The Test Strategy

An integration test for the frontend-backend connection has three parts:

1. **Backend running**: Start the FerrisFeed backend (or use a test database).
2. **Adapter instantiation**: Create an instance of your adapter class pointing at the running backend.
3. **Method calls and assertions**: Call adapter methods and verify the returned objects have the expected shape.

This is not a browser test. You do not need a real browser. You test the data pipeline: adapter HTTP calls -> backend processes request -> adapter maps response -> adapter returns typed object.

### Red Phase - The Failing Test

Create a new integration test file:

```bash
touch ~/code/js/photon/src/lib/api/ferrisfeed/adapter.integration.test.ts
```

Write a simple test that tries to call your backend and fails because the backend is not running:

```typescript
import { describe, it, expect } from 'vitest'
import { FerrisFeedClient } from './adapter'

describe('FerrisFeedClient integration', () => {
  it('connects to the running backend', async () => {
    const client = new FerrisFeedClient('http://localhost:8080', {
      fetchFunction: fetch,
      headers: {},
    })
    
    const site = await client.getSite()
    expect(site.site_view.site.name).toBe('FerrisFeed')
  })
})
```

Run the test:

```bash
cd ~/code/js/photon
npx vitest run src/lib/api/ferrisfeed/adapter.integration.test.ts
```

The test fails because the backend is not running, or because the adapter's `getSite` method makes a request to a path that does not exist on your backend. This is the red phase -- a test that fails because the integration is not working.

### Tips and Hints

When writing integration tests for the adapter, follow these guidelines:

1. Use `fetch` as the fetch function (the real browser/Node fetch API), not a mock.
2. Point the adapter at `http://localhost:8080` (your running backend).
3. Test methods in dependency order: `getSite` first (no auth needed), then `login`, then authenticated methods like `getPosts`.
4. Use `beforeAll` and `afterAll` hooks to verify the backend is reachable and to clean up any test data.

The integration test should test the real data flow. If your backend returns posts with `title` and `body` fields, the test should verify that the adapter returns `post.name` and `post.body` with the correct values.

Here is the key insight: the adapter test is also a backend test. If the adapter fails to map a response, it could be because:

- The mapping function has a wrong field name (adapter bug).
- The backend changed its response format (backend bug).
- The backend is not running (environment issue).

The test cannot distinguish these cases, but it tells you something is wrong in the pipeline.

### Your Turn

Start your backend:

```bash
cd /path/to/FerrisFeed/backend && cargo run &
sleep 3
curl -s http://localhost:8080/api/health
```

Now write a comprehensive integration test. Here is a template:

```typescript
import { describe, it, expect, beforeAll, afterAll } from 'vitest'
import { FerrisFeedClient } from './adapter'

const BACKEND_URL = 'http://localhost:8080'
const TEST_USER = { username: 'testuser', password: 'testpass123' }

describe('FerrisFeedClient integration', () => {
  let client: FerrisFeedClient
  let authClient: FerrisFeedClient
  let jwt: string

  beforeAll(async () => {
    // Verify backend is reachable
    const health = await fetch(`${BACKEND_URL}/api/health`)
    if (!health.ok) {
      throw new Error(`Backend not running at ${BACKEND_URL}`)
    }
  })

  it('getSite returns site info', async () => {
    client = new FerrisFeedClient(BACKEND_URL, {
      fetchFunction: fetch,
      headers: {},
    })
    const site = await client.getSite()
    expect(site).toBeDefined()
    expect(site.site_view.site.name).toBeTruthy()
    expect(site.version).toBeTruthy()
  })

  it('login returns JWT', async () => {
    // Use the unauthenticated client to login
    const loginResult = await client.login({
      username_or_email: TEST_USER.username,
      password: TEST_USER.password,
    })
    expect(loginResult.jwt).toBeTruthy()
    jwt = loginResult.jwt
  })

  it('getPosts returns mapped posts', async () => {
    authClient = new FerrisFeedClient(BACKEND_URL, {
      fetchFunction: fetch,
      headers: { authorization: `Bearer ${jwt}` },
    })
    const result = await authClient.getPosts({ page: 1, limit: 10 })
    expect(result.posts).toBeDefined()
    expect(Array.isArray(result.posts)).toBe(true)
    if (result.posts.length > 0) {
      const post = result.posts[0]
      expect(post.post).toBeDefined()
      expect(post.post.id).toBeDefined()
      expect(post.post.name).toBeDefined()
      expect(post.creator).toBeDefined()
    }
  })

  it('getCommunity returns mapped community', async () => {
    const result = await authClient.listCommunities({})
    expect(result.communities).toBeDefined()
    if (result.communities.length > 0) {
      const comm = result.communities[0]
      expect(comm.community).toBeDefined()
      expect(comm.community.name).toBeDefined()
      expect(comm.community.title).toBeDefined()
    }
  })

  it('search returns categorized results', async () => {
    const result = await authClient.search({ q: 'test', type_: 'All' })
    expect(result.posts).toBeDefined()
    expect(result.communities).toBeDefined()
    expect(result.users).toBeDefined()
  })
})
```

Save this to `~/code/js/photon/src/lib/api/ferrisfeed/adapter.integration.test.ts` and run it:

```bash
cd ~/code/js/photon
npx vitest run src/lib/api/ferrisfeed/adapter.integration.test.ts
```

### Green Phase - One Solution

After fixing any field name mismatches in your mapping functions, the integration test should pass. Here is the expected output:

```
 ✓ src/lib/api/ferrisfeed/adapter.integration.test.ts (4 tests) 142ms

 Test Files  1 passed (1)
      Tests  4 passed (4)
   Start at  14:30:00
   Duration  153ms
```

Each passing test confirms a piece of the data pipeline:

- `getSite` passes: The adapter can reach the backend, parse the response, and return it in `GetSiteResponse` format.
- `login` passes: The authentication flow works. The adapter sends credentials, receives a JWT, and returns it correctly.
- `getPosts` passes: The post list endpoint works. The adapter maps raw posts into `PostView` objects with all required fields.
- `getCommunity` passes: The community endpoint works. The adapter maps raw communities into `CommunityView` objects.
- `search` passes: The search endpoint works. The adapter categorizes results by type.

### Refactor and Try More

Add more integration tests for:

- Creating a post and verifying it appears in the post list.
- Liking a post and verifying the vote count changes.
- Creating a comment on a post.
- Registering a new user (use a unique username each run).
- Logging out and verifying that authenticated calls fail with 401.

Each test exercises a different part of the adapter and uncovers potential field name mismatches.

### Watch Out

Integration tests depend on a running backend with a test database. If you run the tests without starting the backend, they will all fail with connection refused errors. This is expected behavior -- integration tests are not unit tests. They verify that the whole system works together.

To make your tests more reliable, add a helper function that waits for the backend to be ready:

```typescript
async function waitForBackend(url: string, maxRetries = 10): Promise<void> {
  for (let i = 0; i < maxRetries; i++) {
    try {
      const res = await fetch(`${url}/api/health`)
      if (res.ok) return
    } catch {}
    await new Promise(r => setTimeout(r, 1000))
  }
  throw new Error(`Backend not reachable at ${url} after ${maxRetries} retries`)
}
```

Call `waitForBackend` in your `beforeAll` hook to avoid flaky test failures.

---

## Chapter 11.8: Configuring CORS for the Frontend

### The Goal

By the end of this chapter, you will configure Cross-Origin Resource Sharing (CORS) on your FerrisFeed backend so that the Photon frontend can make API calls from a different origin (port or domain). You will understand what CORS is, why it matters, and how to configure it correctly for both development and production.

### What Is CORS?

CORS is a browser security mechanism that controls which web pages can make requests to a different origin. An origin is defined by the protocol (http/https), host (domain), and port. Two URLs with different ports are different origins.

In development, your frontend runs on `http://localhost:5173` and your backend runs on `http://localhost:8080`. These are different origins (different ports). When the frontend tries to make an API call to the backend, the browser checks whether the backend's CORS headers allow the request.

Without CORS headers, the browser blocks the request and shows this error in the console:

```
Access to fetch at 'http://localhost:8080/api/posts' from origin 'http://localhost:5173' 
has been blocked by CORS policy: No 'Access-Control-Allow-Origin' header is present 
on the requested resource.
```

### How CORS Works

The browser sends a preflight request (an OPTIONS request) before the actual request. The backend must respond with the right CORS headers to allow the request. The key headers are:

- `Access-Control-Allow-Origin`: Which origins are allowed. Can be `*` (any origin) or a specific origin like `http://localhost:5173`.
- `Access-Control-Allow-Methods`: Which HTTP methods are allowed (GET, POST, PUT, DELETE, OPTIONS).
- `Access-Control-Allow-Headers`: Which custom headers are allowed (like `Authorization` for JWT).
- `Access-Control-Allow-Credentials`: Whether cookies and auth headers are allowed.
- `Access-Control-Max-Age`: How long the preflight result can be cached.

Your backend already has a CORS layer configured in `main.rs`:

```rust
use tower_http::cors::{Any, CorsLayer};

let cors = CorsLayer::new()
    .allow_origin(Any)
    .allow_methods(Any)
    .allow_headers(Any);
```

This configuration allows any origin, any method, and any header. It is permissive -- great for development but too open for production. For development, it works perfectly. Your Photon frontend at `http://localhost:5173` can call your backend at `http://localhost:8080` without any CORS issues.

### Red Phase - The Failing Test

Stop your backend and comment out the CORS layer to simulate a misconfigured backend:

```rust
// Comment out or remove the CORS layer
// let cors = CorsLayer::new()
//     .allow_origin(Any)
//     .allow_methods(Any)
//     .allow_headers(Any);
// ...
// .layer(cors)  // Comment this out too
```

Restart the backend and try to load the frontend:

```bash
cd /path/to/FerrisFeed/backend && cargo run
cd ~/code/js/photon && npx vite dev --port 5173
```

Open `http://localhost:5173` in your browser. Open the developer console (F12). You will see CORS errors like:

```
Access to fetch at 'http://localhost:8080/api/posts' from origin 'http://localhost:5173' 
has been blocked by CORS policy
```

The frontend loads its own HTML and JavaScript, but every API call fails. The page is blank or shows an error message. That is the red phase -- CORS is blocking the connection between frontend and backend.

### Tips and Hints

The CORS layer in your backend uses the `tower_http` crate. The `Any` value is a wildcard that allows everything. In production, you should replace `Any` with specific values:

```rust
use tower_http::cors::{CorsLayer, Origin};

let cors = CorsLayer::new()
    .allow_origin(Origin::exact("https://ferrisfeed.example.com".parse().unwrap()))
    .allow_methods([Method::GET, Method::POST, Method::PUT, Method::DELETE, Method::OPTIONS])
    .allow_headers([header::AUTHORIZATION, header::CONTENT_TYPE]);
```

This restricts CORS to your actual frontend domain.

For development, you can also configure SvelteKit's dev server to proxy API requests, avoiding CORS entirely. Add a `vite.config.ts` file:

```typescript
import { sveltekit } from '@sveltejs/kit/vite'
import { defineConfig } from 'vite'

export default defineConfig({
  plugins: [sveltekit()],
  server: {
    proxy: {
      '/api': {
        target: 'http://localhost:8080',
        changeOrigin: true,
      },
    },
  },
})
```

With this proxy, the frontend dev server forwards `/api/*` requests to the backend. The browser sees all requests as same-origin (to port 5173), so no CORS is needed. This is a cleaner setup for development.

### Your Turn

Open `/path/to/FerrisFeed/backend/src/main.rs`. Find the CORS configuration (around line 61-64). Read the current configuration:

```rust
let cors = CorsLayer::new()
    .allow_origin(Any)
    .allow_methods(Any)
    .allow_headers(Any);
```

This is fine for development. For production, change it to restrict origins:

```rust
use tower_http::cors::{CorsLayer, Origin};
use axum::http::{Method, header};

let cors = CorsLayer::new()
    .allow_origin(Origin::exact(
        std::env::var("FRONTEND_URL")
            .unwrap_or_else(|_| "http://localhost:5173".to_string())
            .parse()
            .unwrap()
    ))
    .allow_methods([Method::GET, Method::POST, Method::PUT, Method::DELETE, Method::OPTIONS])
    .allow_headers([header::AUTHORIZATION, header::CONTENT_TYPE]);
```

Add a `FRONTEND_URL` environment variable to your backend's configuration or `.env` file:

```
FRONTEND_URL=http://localhost:5173
```

Now your CORS only allows requests from the frontend's origin.

Test the CORS by making an OPTIONS preflight request:

```bash
curl -X OPTIONS -H "Origin: http://localhost:5173" \
  -H "Access-Control-Request-Method: GET" \
  -H "Access-Control-Request-Headers: authorization" \
  -v http://localhost:8080/api/posts 2>&1 | grep -i "access-control"
```

You should see the CORS headers in the response:

```
< access-control-allow-origin: http://localhost:5173
< access-control-allow-methods: GET, POST, PUT, DELETE, OPTIONS
< access-control-allow-headers: authorization, content-type
```

Now try with a disallowed origin:

```bash
curl -X OPTIONS -H "Origin: https://evil.com" \
  -H "Access-Control-Request-Method: GET" \
  -v http://localhost:8080/api/posts 2>&1 | grep -i "access-control"
```

The `access-control-allow-origin` header should be missing or different from `https://evil.com`. The browser would block this request.

### Green Phase - One Solution

The production-ready CORS configuration for FerrisFeed is:

```rust
use tower_http::cors::{CorsLayer, Origin};
use axum::http::{Method, header};

let frontend_url = std::env::var("FRONTEND_URL")
    .unwrap_or_else(|_| "http://localhost:5173".to_string());

let cors = CorsLayer::new()
    .allow_origin(Origin::exact(frontend_url.parse().unwrap()))
    .allow_methods([
        Method::GET,
        Method::POST,
        Method::PUT,
        Method::DELETE,
        Method::PATCH,
        Method::OPTIONS,
    ])
    .allow_headers([
        header::AUTHORIZATION,
        header::CONTENT_TYPE,
        header::ACCEPT,
    ])
    .allow_credentials(true)
    .max_age(std::time::Duration::from_secs(86400));
```

This configuration:

- Restricts origins to your frontend URL (read from `FRONTEND_URL` env var).
- Allows the HTTP methods your backend supports.
- Allows the headers your frontend sends (Authorization for JWT, Content-Type for JSON).
- Enables credentials so cookies and auth headers work.
- Sets a max age of 24 hours so the browser caches the preflight result and does not send one on every request.

### Verify End-to-End Without CORS

For the cleanest development setup, configure the Vite proxy to avoid CORS entirely:

Create `~/code/js/photon/vite.config.ts`:

```typescript
import { sveltekit } from '@sveltejs/kit/vite'
import { defineConfig } from 'vite'

export default defineConfig({
  plugins: [sveltekit()],
  server: {
    proxy: {
      '/api': {
        target: 'http://localhost:8080',
        changeOrigin: true,
      },
    },
  },
})
```

Now restart the dev server. All `/api/*` requests from the frontend are proxied to the backend. The browser sees them as same-origin requests to port 5173, so CORS is not involved.

### Watch Out

The Vite proxy only works in development (`vite dev`). In production, you need either CORS or a reverse proxy like Nginx.

When you deploy to production, decide which approach to use:

1. **Same domain, different paths**: Put frontend and backend behind the same reverse proxy. The frontend serves at `https://ferrisfeed.example.com/` and the backend serves at `https://ferrisfeed.example.com/api/`. No CORS needed because both are same-origin.

2. **Different domains**: Frontend at `https://app.ferrisfeed.example.com` and backend at `https://api.ferrisfeed.example.com`. CORS is required.

3. **Same domain, different ports**: Both on the same domain but different ports. CORS is required because ports define origins.

Option 1 is the simplest and most performant. Set up Nginx or Caddy to serve the Photon static build at `/` and proxy `/api/*` to your Rust backend. No CORS configuration needed at all.

---

## Summary

In Part 11, you connected your FerrisFeed Rust backend to the Photon SvelteKit frontend. You learned the adapter pattern that lets Photon work with multiple backend types. You configured environment variables to point the frontend at your backend. You studied the `BaseClient` abstract class and its 87 abstract methods that define the API surface every adapter must implement. You read the `ThreadlightClient` adapter in detail, understanding how `mapPost`, `mapCommunity`, and `mapUser` translate backend JSON into Photon's expected format. You created a custom `FerrisFeedClient` adapter tailored to your backend. You built the frontend as a production Node server. You wrote integration tests that verify the full data pipeline from HTTP call to mapped response. Finally, you configured CORS so the frontend can communicate with the backend across different origins.

Your stack is now a full web application. The Rust backend handles data persistence, authentication, and business logic. The Photon frontend provides a beautiful, responsive user interface. The adapter layer in between translates one into the other.

Here is what each chapter covered:

**11.1** introduced the adapter architecture: the abstract `BaseClient` interface, the concrete adapter implementations, and the `client()` factory function. You learned why an adapter pattern is necessary for a frontend that supports multiple backend types.

**11.2** covered environment variable configuration. You set `PUBLIC_INSTANCE_URL`, `PUBLIC_INSTANCE_TYPE`, and `PUBLIC_LOCK_TO_INSTANCE` in a `.env` file. You learned how each variable controls the frontend's connection to the backend.

**11.3** explored the `BaseClient` abstract class in depth. You categorized all 87 abstract methods by feature area (site, auth, posts, comments, communities, admin, etc.). You learned about the `ClientType` discriminated union and the `fetchInfo` static method for auto-detection.

**11.4** dissected the `ThreadlightClient` adapter. You read the `mapPost`, `mapCommunity`, and `mapUser` functions line by line. You understood how each backend field maps to Photon's expected shape. You added fallback chains to handle multiple backends' field naming conventions.

**11.5** guided you through creating a custom `FerrisFeedClient` adapter. You created the adapter file, implemented mapping functions, added essential API methods, and stubbed the rest. You registered the adapter in the factory function and updated the client type definitions.

**11.6** covered building and serving the frontend. You built with the Node adapter, started the production server, and created a startup script that runs both backend and frontend together.

**11.7** was about integration testing. You wrote tests that create a real adapter instance, make real HTTP calls to the running backend, and verify the mapped responses match Photon's expected format.

**11.8** explained CORS configuration. You read the existing permissive CORS layer, hardened it for production, and learned how to use Vite's dev proxy to avoid CORS entirely during development.

Your FerrisFeed application is now a full-stack web application from database to browser.

---

## Last 500 Words

The adapter pattern is your key to flexibility. If you later decide to change your API structure, you update the adapter, not the entire frontend. If you want to support a different frontend, you write a new adapter that speaks your backend's language. The separation of concerns keeps each layer focused and replaceable.

The environment variables you set in Chapter 11.2 are the control panel for your deployment. `PUBLIC_INSTANCE_URL` points the frontend at the backend. `PUBLIC_INSTANCE_TYPE` selects the adapter. `PUBLIC_LOCK_TO_INSTANCE` prevents users from wandering off to other instances. These three variables are all you need to connect a fully functional frontend to your backend.

The `BaseClient` abstract class is the contract between the frontend and every possible backend. Its 87 abstract methods define every feature Photon can display. Your adapter does not need to implement all of them -- stubs that throw "Not implemented" are perfectly fine for features your backend does not support. Photon's components check for errors and hide functionality that is not available.

The mapping functions are where the real work happens. They are pure functions -- they take data in, transform it, and return data out. They do not make network calls. They do not read from databases. They just map field names and provide defaults for missing values. This purity makes them easy to test, easy to debug, and easy to extend.

CORS is a common stumbling block for new developers. The error messages are opaque, and the solution feels like magic headers. But once you understand the mechanism -- the browser asks the server for permission before making cross-origin requests -- it becomes straightforward. For development, use the Vite proxy to bypass CORS entirely. For production, configure CORS with exact origins and methods, or use a reverse proxy to avoid cross-origin requests altogether.

You now have a working full-stack application. Your Rust backend serves data through a well-structured API. Your Photon frontend renders that data as a beautiful, responsive user interface. The adapter layer between them translates your backend's JSON into the format Photon's components expect. The entire pipeline -- from PostgreSQL row through Axum handler through adapter mapping through Svelte component rendering to browser pixel -- is complete.

In Part 12, you will take this full-stack application and prepare it for the real world. You will write a comprehensive test suite. You will containerize the application with Docker. You will deploy it to a production server. You will set up monitoring, logging, and backup. The code you wrote in Parts 0 through 11 will become a running, breathing social media platform that real people can use.
