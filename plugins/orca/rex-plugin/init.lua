-- Entrypoint for the Rex Orca plugin.
-- From ~/.config/rex/init.lua:
--   dofile(os.getenv("HOME") .. "/Code/rex-tui/plugins/orca/rex-plugin/init.lua").setup{}
local here = (debug and debug.getinfo(1, "S").source or ""):match("^@?(.*)/[^/]*$")
if not here or here == "" then
  here = os.getenv("REX_ORCA_HOME")
end
if not here or here == "" then
  error("rex-orca: cannot find plugin directory; set REX_ORCA_HOME")
end
package.path = here .. "/lua/?.lua;" .. here .. "/lua/?/init.lua;" .. package.path
return require("rex_orca")
