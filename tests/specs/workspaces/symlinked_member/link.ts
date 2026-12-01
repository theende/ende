// root/link is a link to ../real/m, a member root lists. alias is a link to
// the workspace ws, and m_link one to its member ws/m.
Ende.symlinkSync("../real/m", "root/link");
Ende.symlinkSync("ws", "alias");
Ende.symlinkSync("ws/m", "m_link");
