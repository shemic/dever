const { registerNavigation } = require('./navigation.cjs');

function activate(context) {
  registerNavigation(context);
}

module.exports = { activate };
