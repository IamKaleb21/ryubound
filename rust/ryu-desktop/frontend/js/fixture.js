// Sample data for a page opened outside the app (`?fixture=world`, `?fixture=battle`,
// `?fixture=empty`) and for the panel's own tests. It is labelled "sample data" on screen wherever it
// appears: it is not this machine's state, it exists so the layout can be seen and restyled without
// the engine.
//
// The messages are contract v2 (see odd/tasks/ryu-binder.md): the party entry an app run sends,
// with gender, shiny, status, types, ability, nature and moves; the run's next level cap; and the
// fight the battle reader decoded. The numbers are the ones proposal C draws: Ruta 19, Luke the
// Bulbasaur against a wild Fletchling, a 39% throw, and nando and willow in the room.

export const fixture = {
  info: {
    config: {
      rom: '/home/kesha/games/Boundless Black 2.nds',
      sav: '/home/kesha/games/Boundless Black 2.sav',
      name: 'Kesha',
      room: 'boundless',
      host: true,
      join: '',
    },
    config_path: '~/.config/ryubound/config.toml',
    backup_dir: '~/.local/share/ryubound/backups',
    core: '~/.local/share/ryubound/melondsds_libretro.so',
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
  config: { rom: null, sav: null, name: 'Player', room: 'boundless', host: false, join: '' },
  host_address: null,
};

const luke = {
  key: 'k1',
  species: 1,
  name: 'BULBASAUR',
  nickname: 'Luke',
  level: 11,
  hp: 33,
  maxHp: 33,
  item: null,
  isEgg: false,
  dead: false,
  gender: 'M',
  shiny: false,
  status: null,
  types: ['Grass', 'Poison'],
  ability: 'Overgrow',
  nature: 'Modest',
  moves: [
    { name: 'Tackle', type: 'Normal', power: 40, category: 'physical' },
    { name: 'Growl', type: 'Normal', power: null, category: 'status' },
    { name: 'Vine Whip', type: 'Grass', power: 45, category: 'physical' },
    { name: 'Leech Seed', type: 'Grass', power: null, category: 'status' },
  ],
};

const webito = {
  key: 'k2',
  species: 824,
  name: 'BLIPBUG',
  nickname: 'webito',
  level: 7,
  hp: 22,
  maxHp: 22,
  item: null,
  isEgg: false,
  dead: false,
  gender: null,
  shiny: false,
  status: null,
  types: ['Bug'],
  ability: null,
  nature: null,
  moves: [],
};

const paloma = {
  key: 'k3',
  species: 661,
  name: 'FLETCHLING',
  nickname: 'paloma',
  level: 7,
  hp: 23,
  maxHp: 23,
  item: 'Pok\u00e9 Ball',
  isEgg: false,
  dead: false,
  gender: 'F',
  shiny: false,
  status: null,
  types: ['Normal', 'Flying'],
  ability: null,
  nature: null,
  moves: [],
};

const nando = {
  party: [
    {
      key: 'n1', species: 498, name: 'TEPIG', nickname: '', level: 12, hp: 36, maxHp: 40,
      types: ['Fire'], gender: 'M',
    },
    {
      key: 'n2', species: 504, name: 'PATRAT', nickname: '', level: 5, hp: 0, maxHp: 22,
      types: ['Normal'], dead: true,
    },
  ],
  zone: null,
  place: 'Pueblo Ocre',
  badges: 1,
  battle: false,
};

const willow = {
  party: [
    {
      key: 'w1', species: 495, name: 'SNIVY', nickname: '', level: 14, hp: 41, maxHp: 58,
      types: ['Grass'], status: 'PSN',
    },
    {
      key: 'w2', species: 519, name: 'PIDOVE', nickname: '', level: 9, hp: 46, maxHp: 50,
      types: ['Normal', 'Flying'],
    },
  ],
  zone: null,
  place: 'Ciudad Virbank',
  badges: 1,
  battle: false,
};

const you = {
  type: 'me',
  party: [luke, webito, paloma],
  zone: 443,
  place: 'Ruta 19',
  badges: 0,
  battle: false,
  cap: { boss: 'Cheren', level: 13 },
  fight: null,
};

const room = [
  { type: 'snapshot', room: 'boundless', players: { nando, willow } },
  { type: 'presence', room: 'boundless', online: ['imkaleb21', 'nando'] },
  { type: 'status', paused: false, speed: 2, pad: null },
];

// Sample trades: one card per phase the Binder shows, with a mon shaped like a party entry plus
// its 0-5 slot. `give`/`get` are viewer-relative (L9): give is this player's mon, get the one
// they receive. The snapshot brings most of them; the last arrives as a single `trade` change.
const sampleTrades = [
  {
    id: 'sample-offered', role: 'proposer', partner: 'nando', phase: 'offered',
    give: { ...webito, slot: 1 }, get: null,
  },
  {
    id: 'sample-incoming', role: 'partner', partner: 'willow', phase: 'offered',
    give: null, get: { ...nando.party[0], slot: 0 },
  },
  {
    id: 'sample-answered', role: 'proposer', partner: 'nando', phase: 'answered',
    give: { ...luke, slot: 0 }, get: { ...nando.party[0], slot: 0 },
  },
  {
    id: 'sample-partner-answered', role: 'partner', partner: 'willow', phase: 'answered',
    give: { ...paloma, slot: 2 }, get: { ...willow.party[0], slot: 0 },
  },
  {
    id: 'sample-confirmed', role: 'proposer', partner: 'nando', phase: 'confirmed',
    give: { ...paloma, slot: 2 }, get: { ...nando.party[0], slot: 0 },
  },
  {
    id: 'sample-written', role: 'proposer', partner: 'willow', phase: 'written',
    give: { ...webito, slot: 1 }, get: { ...willow.party[0], slot: 0 },
  },
  {
    id: 'sample-saved', role: 'partner', partner: 'nando', phase: 'saved',
    give: { ...luke, slot: 0 }, get: { ...nando.party[1], slot: 1 },
  },
  {
    id: 'sample-declined', role: 'proposer', partner: 'willow', phase: 'declined',
    give: { ...paloma, slot: 2 }, get: null,
  },
  {
    id: 'sample-cancelled', role: 'partner', partner: 'nando', phase: 'cancelled',
    give: null, get: { ...nando.party[0], slot: 0 },
  },
  {
    id: 'sample-failed', role: 'proposer', partner: 'willow', phase: 'failed',
    give: { ...luke, slot: 0 }, get: { ...willow.party[1], slot: 1 },
    error: 'The other game did not answer.',
  },
];

/** The `trade` and `trades` messages the sample pages apply (one of every phase). */
export const tradeMessages = [
  { type: 'trades', trades: sampleTrades.slice(0, -1) },
  { type: 'trade', trade: sampleTrades[sampleTrades.length - 1] },
];

/** The overworld: three sleeves, no fight, two friends in the room, a sample of every trade phase. */
export const worldMessages = [
  you,
  ...room,
  ...tradeMessages,
  { type: 'world', on: true, available: true, shown: ['nando'] },
];

/** The overworld with the shared world unavailable (the ROM could not be patched). */
export const worldUnavailableMessages = [
  you,
  ...room,
  { type: 'world', on: false, available: false, shown: [] },
];

/** The wild encounter: Fletchling on the left, Luke out, four moves, a 39% throw. */
export const battleMessages = [
  {
    ...you,
    battle: true,
    fight: {
      kind: 'wild',
      active: [1],
      foes: [
        {
          species: 661,
          name: 'FLETCHLING',
          level: 2,
          gender: 'M',
          shiny: false,
          hp: 13,
          maxHp: 13,
          status: null,
          types: ['Normal', 'Flying'],
          moves: [{ name: 'Tackle', type: 'Normal', power: 40, category: 'physical' }],
        },
      ],
      catch: 39,
    },
  },
  ...room,
  // While in battle, a trade that already has both picks waits for the fight to end.
  {
    type: 'trade',
    trade: {
      id: 'sample-battle-confirmed', role: 'proposer', partner: 'nando', phase: 'confirmed',
      give: { ...luke, slot: 0 }, get: { ...nando.party[0], slot: 0 },
    },
  },
];

/** The name the fixture pages play as. */
export const fixtureName = 'imkaleb21';
