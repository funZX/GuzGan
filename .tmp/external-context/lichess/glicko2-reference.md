---
source: lichess-org/lila modules/rating/src/main/Glicko.scala (fetched 2026-12-22) + open-chess-core 0.1.8 glicko.rs (docs.rs source view) as Rust-shaped math reference
library: Glicko-2
topic: lichess rating algorithm — exact constants + per-game update math
official_docs: https://github.com/lichess-org/lila ; Glickman's Glicko-2 paper
---

# Lichess-style Glicko-2 for GuzGan

## Constants (verified against lila `Glicko.scala`)
- scale = 173.7178
- tau = 0.75
- epsilon = 0.000001 (Illinois iteration tolerance)
- default rating = (rating 1500, deviation 500, volatility 0.09)
- deviation clamped to [45, 500]
- rating clamped to [400, 4000]
- provisional while deviation > 110
- defaultVolatility 0.09, maxVolatility 0.1
- lila's `maxRatingDelta` = 700 (max change from a single game, informational)
- lila also has `ratingPeriodsPerDay = 0.21436` for inactivity RD growth.
  **Documented simplification for GuzGan**: each game is its own rating period and inactivity
  RD inflation is NOT implemented (like open-chess-core's "as Lichess does" per-game update).

## Per-game update (single opponent, one game = one rating period)
Given player `(mu, phi, sigma)` and opponent `(mu_j, phi_j)`, score `s` in {1, 0.5, 0}:

1. `mu = (rating - 1500) / 173.7178`; `phi = deviation / 173.7178` (same transform for opponent)
2. `g = 1 / sqrt(1 + 3 * phi_j^2 / pi^2)`
3. `E = 1 / (1 + exp(-g * (mu - mu_j)))`
4. `v = 1 / (g^2 * E * (1 - E))`
5. `delta = v * g * (s - E)`
6. `sigma' = volatility_update(phi, sigma, v, delta)`  — Illinois algorithm below
7. `phi_star = sqrt(phi^2 + sigma'^2)`
8. `phi' = 1 / sqrt(1/phi_star^2 + 1/v)`
9. `mu' = mu + phi'^2 * g * (s - E)`
10. `rating' = mu' * 173.7178 + 1500` clamped [400, 4000]; `deviation' = phi' * 173.7178` clamped [45, 500]; `volatility' = sigma'`

## Illinois algorithm (Glickman paper step 5)
- `a = ln(sigma^2)`
- `f(x) = e^x * (delta^2 - phi^2 - v - e^x) / (2 * (phi^2 + v + e^x)^2)  -  (x - a) / tau^2`
- Initial bounds: `A = a`; if `delta^2 > phi^2 + v` then `B = ln(delta^2 - phi^2 - v)`,
  else `k = 1; while f(a - k*tau) < 0 { k += 1 }; B = a - k*tau`
- Iterate while `|B - A| > 1e-6` (cap ~100 iterations):
  `C = A + (A - B) * fA / (fB - fA)`; if `f(C) * fB <= 0` then `{ A = B; fA = fB }` else `{ fA /= 2 }`; `B = C; fB = f(C)`
- Result: `sigma' = exp(A / 2)`

## Engine rating entry (GuzGan decision)
The engine plays at the user-selected max rating: opponent = `(rating = selected_max, deviation = 45, volatility = 0.09)`.

## Sanity properties (must hold in tests)
- default vs default + draw -> rating stays ~1500, deviation decreases, both provisional initially
- win/loss between equal players is symmetric (sum of deltas ~ 0)
- established players (low RD) move little; provisional players (RD 500) move a lot
- all outputs stay within clamps
