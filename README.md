# Outfit Tools

Everything for clothes in one mod, in one menu (**F7**). It has three parts, each with its own
Enabled switch:

- **Outfit Lock**: lock your full outfit, or single clothing slots (hats, hair, tops, bottoms,
  underwear, shoes, accessories), against forced clothing changes. A Clothing Only mode leaves hair,
  skin, makeup and tattoos alone. Jason and Lucia each get Home, Workout and Outside presets, with an
  optional automatic Home <-> Outside switch. Mark as many places as you like as Home (up to 10),
  each with its own radius. Optionally, the protagonist you aren't playing keeps
  their own locked outfit too.
- **Outfit Layers**: free layering. Wear jackets over dresses, socks with slippers, several tops,
  hats with masks or glasses, and stacked belts, pouches, holsters and gear. Pin a base outfit and
  merge the next piece onto it, browse loaded pieces and layer them on top, undo up to 16 steps.
- **NPC Slot Unequip** (also on **Num 5**): take chosen clothing slots off nearby NPCs, and optionally
  yourself, with Revert All and Auto-Load.

Outfit Tools replaces the separate Outfit Lock, Better Outfit Layers and NPC Slot Unequip mods. On
its first start it takes over their saved settings, presets and pinned outfits.

A [VIper](https://github.com/viper-community/viper) mod for GTA VI. Install it from the mod store
in the VIper launcher (its store id is still `outfit-lock`).

## Keys

| Key | Opens |
| --- | --- |
| F7 (`menu`) | the Outfit Tools menu |
| Numpad5 (`npc_menu`) | the NPC Slot Unequip page |
| unbound (`layers_menu`) | the Outfit Layers page |

Rebind them in the launcher's Key Bindings tab.

## Building

```sh
rustup target add x86_64-pc-windows-msvc
cargo build --release --locked
```

The DLL is `target/x86_64-pc-windows-msvc/release/viper_outfit_lock.dll`. The NPC clothing index
comes from the `viper-npc-index` crate of the VIper repository.

## Releasing

Bump `version` in `Cargo.toml`, add a `## v<version>` section to `CHANGELOG.md`, and merge the
change into `main` through a pull request. GitHub Actions builds and attests the DLL, and the
VIper marketplace publishes it after its checks. See
[docs/mod-repos.md](https://github.com/viper-community/viper/blob/main/docs/mod-repos.md).

Don't edit `.github/` or `CODEOWNERS`: they come from the VIper template.

## License

GPL-3.0-or-later. See `LICENSE`.

## Credits

- **Prince Sora** (`@princesora`, [Discord](https://discord.com/users/160186639761539072)) — Disable Forced Clothing Threshold & contextual presets request
- **deidarazika** (`@davii02_`, [Discord](https://discord.com/users/734985859191013510)) — Better Outfit Layers request
- **Zain** (`@zain37`, [Discord](https://discord.com/users/266222405570002949)) — NPC Slot Unequip request
