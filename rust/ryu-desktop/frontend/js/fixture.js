// Sample data for a page opened outside the app (`?fixture=launcher`, `?fixture=game`) and for the
// panel's own tests. It is labelled "sample data" on screen wherever it appears: it is not this
// machine's state, it exists so the layout can be seen and restyled without the engine.
//
// The player, the place and the team are the save the spike was measured with (see the README).

export const fixture = {
  info: {
    config: {
      rom: '/home/kesha/games/Boundless Black 2.nds',
      sav: '/home/kesha/games/Boundless Black 2.sav',
      name: 'Kesha',
      host: true,
      join: '',
    },
    config_path: '~/.config/ryu/config.toml',
    backup_dir: '~/.local/share/ryu/backups',
    core: '~/.local/share/ryu/melondsds_libretro.so',
    core_error: null,
    host_address: 'ws://192.168.1.24:7878/ws',
    room_page: 'http://192.168.1.24:7878/?room=boundless',
    rom_name: 'Boundless Black 2',
    rom_code: 'IMWE',
  },
  started: { ws_port: 0, ws_token: 'fixture' },
};

/** The empty launcher: what a first run looks like before anything is chosen. */
export const emptyInfo = {
  ...fixture.info,
  config: { rom: null, sav: null, name: 'Player', host: false, join: '' },
  host_address: null,
};

/** The messages the panel is built from, in the order the backend sends them. */
export const fixtureMessages = [
  {
    type: 'me',
    party: [
      { key: 1, species: 571, name: 'Zoroark', nickname: 'Kage', level: 42, hp: 118, maxHp: 130, item: 'Black Glasses' },
      { key: 2, species: 6, name: 'Charizard', nickname: '', level: 45, hp: 74, maxHp: 141, item: 'Charcoal' },
      { key: 3, species: 149, name: 'Dragonite', nickname: 'Mochi', level: 48, hp: 12, maxHp: 162, item: null },
      { key: 4, species: 94, name: 'Gengar', nickname: 'Grin', level: 40, hp: 0, maxHp: 121, item: 'Sitrus Berry', dead: true },
      { key: 5, species: 143, name: 'Snorlax', nickname: '', level: 43, hp: 176, maxHp: 176, item: 'Leftovers' },
      { key: 6, species: 133, name: 'Eevee', nickname: 'Miso', level: 1, hp: 12, maxHp: 12, isEgg: false },
    ],
    zone: 14,
    place: 'Pueblo Ocre',
    badges: 3,
    battle: false,
  },
  {
    type: 'snapshot',
    room: 'boundless',
    players: {
      Kesha: {
        party: [
          { key: 1, name: 'Zoroark', nickname: 'Kage', level: 42, hp: 118, maxHp: 130, item: 'Black Glasses' },
          { key: 3, name: 'Dragonite', nickname: 'Mochi', level: 48, hp: 12, maxHp: 162 },
          { key: 4, name: 'Gengar', nickname: 'Grin', level: 40, hp: 0, maxHp: 121, dead: true },
        ],
        zone: 14,
        place: 'Pueblo Ocre',
        badges: 3,
        battle: false,
      },
      Willow: {
        party: [
          { key: 1, name: 'Serperior', nickname: 'Laurel', level: 51, hp: 96, maxHp: 151, item: 'Miracle Seed' },
          { key: 2, name: 'Chandelure', nickname: '', level: 49, hp: 61, maxHp: 134, item: 'Wise Glasses' },
          { key: 3, name: 'Larvesta', nickname: 'Ember', level: 12, hp: 9, maxHp: 39 },
        ],
        zone: 3,
        place: 'Bosque Azul',
        badges: 5,
        battle: true,
      },
      Nando: {
        party: [
          { key: 1, name: 'Krookodile', nickname: 'Fang', level: 44, hp: 0, maxHp: 150, dead: true },
          { key: 2, name: 'Swanna', nickname: '', level: 41, hp: 82, maxHp: 118, item: 'Mystic Water' },
        ],
        zone: 9,
        place: 'Ruta 4',
        badges: 2,
        battle: false,
      },
    },
  },
  { type: 'presence', room: 'boundless', online: ['Kesha', 'Willow'] },
  { type: 'status', paused: false, speed: 2, pad: 'DualSense' },
];
