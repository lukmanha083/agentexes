// The gateway beside the time series and its door, for `npm run bench`.

import gateway from "../src/index";
import door from "../../../timeseries/worker/src/index";

export { Site } from "../../../timeseries/worker/src/site";

export default {
  fetch: (request, env) => (new URL(request.url).pathname.startsWith("/sites/") ? door : gateway).fetch(request, env),
};
