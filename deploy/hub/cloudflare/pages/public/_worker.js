export default {
  fetch(request, env) {
    return env.HUB.getByName("hub").fetch(request);
  },
};
