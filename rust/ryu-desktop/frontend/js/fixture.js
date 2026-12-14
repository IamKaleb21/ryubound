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
  config: { rom: null, sav: null, name: 'Player', host: false, join: '' },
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

/** The overworld: three sleeves, no fight, two friends in the room. */
export const worldMessages = [you, ...room];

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
];

/** The name the fixture pages play as. */
export const fixtureName = 'imkaleb21';
