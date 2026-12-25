// The app code of docs/design.md, Section 1.3. It uses the public interface without opt-in.
package sample

import android.app.Application
import io.github.courier.mobile.CourierGateway

class DemoApp : Application() {
    lateinit var gateway: CourierGateway

    override fun onCreate() {
        super.onCreate()
        // Create the gateway at app start. It continues with the stored choice of the user.
        gateway = CourierGateway(this)
        gateway.resume()
    }
}

fun onSwitch(app: DemoApp, on: Boolean) {
    app.gateway.setLimits { it.copy(enabled = on) }
}
