/*! nt {"api":1} */
setTimeout(() => { for (let i = 0; i < 2000; i++) { nt.sound.channels[0].stop(); } nt.log("stopped"); }, 0);
