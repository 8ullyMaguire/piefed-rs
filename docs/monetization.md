# Monetisation — piefed

Programme spec: `/home/alvaro/secondbrain/10-Projects/2026-10-29-estate-monetization-spec.md`
Phases and order: `/home/alvaro/secondbrain/10-Projects/2026-10-29-monetization-roadmap.md`

## This product

Mainstream display (AdSense), gated on traffic: only worth wiring above 20k pageviews/month.

## Where the code goes

* `frontend/index.html — SPA shell`
* `frontend/src/ — post and community routes`
* `backend config env — ADS_ENABLED, ADS_CLIENT`

## Known gap

SPA beacon; and traffic.

## Rules that are not negotiable (full list in the programme spec)

* No ad before an age gate, on an error page, or on any `/api/*` path — the estate's no-trap gate checks
  the last one.
* Every slot has a reserved height; CLS stays at 0. A banner that pushes text is worse than no banner.
* Consent before any personalised ad; non-personalised is the default, not the fallback.
* Adult inventory uses adult networks only. A mainstream network on this surface ends that account.

## Measurement

`~/estate-gates/pageviews.sh` on thinkcentre reports this host's pageviews; `rpm.py` prints RPM against
`revenue.csv`. Nothing here counts as measured until both are non-zero for a full week.
