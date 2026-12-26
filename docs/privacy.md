# Privacy

This page is for app developers. The first part states what the library does
with data. The second part has text blocks that you can adapt for your users.
It is not legal advice. Check the text against your app, your other libraries
and the law that applies to you.

## Facts

The library sends data only to the servers that nearby devices name. It sends
nothing to the authors of the library and nothing to you. A device can name any
server, and the gateway accepts a server only if it answers as a Courier server
over TLS.

| Party | What it learns |
|-------|----------------|
| Server of a nearby device | The IP address of the phone and the time of each connection. The message of the device (encrypted). The rotating identifier of a device that the phone heard, when, and the signal strength, also without a message |
| Server, if location is on | In addition the position of the phone at the time when it picked up a message: rounded to about 1 km for every server, and as exact as the phone knows it only for servers that the user chose |
| Any server name that a Bluetooth sender presents | The IP address of the phone and the time, from one check. At most 30 such checks per hour |
| DNS resolver and network operator | The names of the servers |
| Person with access to the stored file | Encrypted messages, rotating identifiers, server names, limits, counters. No keys |

The phone cannot read or change the messages. It sends no identifier of itself,
no cookie and no credentials. A server can link requests by the IP address.

| Stored data | Kept for |
|-------------|----------|
| Messages in both directions | At most 24 h |
| Server names | At most 7 days |
| Servers that the user chose for the exact position | Until the user removes them. `erase()` keeps them |
| Position of the phone | Not stored |
| Limits and counters | Until the app is removed. `erase()` deletes the counters |

The library removes expired data while the app runs. If the app does not run,
the data stays in the file until the next start. The default size limit of the
message cache is 1 MiB. The file is excluded from backups. On iOS it is
readable after the first unlock of the phone. The protection class was not
verified on a phone.

## Text blocks

Replace the words in square brackets. Remove the sentences about features that
your app does not offer.

### Before the user switches the gateway on

> **Help devices near you send messages**
>
> Your phone can forward messages of Courier devices near you, also devices of
> other people. The messages are encrypted. You and [app name] cannot read
> them.
>
> While this is on:
> - Your phone uses Bluetooth, your Internet connection and some battery.
> - The servers of these devices see your IP address, which shows your
>   approximate region and network provider. They also learn when your phone
>   was near their devices and how strong the signal was.
> - Your location is not sent.
> - Mobile data is not used unless you allow it.
>
> You can switch this off at any time.
>
> [Switch on] [Not now]

### Switch for location

> **Add your location**
>
> When your phone picks up a message, [app name] asks it for one location.
> The servers of the devices near you then also receive your location,
> rounded to about 1 km. They can use it to find out where a device was, and
> so where your phone was. Location is off unless you switch it on.

### Choice of servers for the exact location (`exact`)

> **Servers with precise location**
>
> The servers that you choose here get your location as exact as your phone
> knows it. Every other server gets it rounded to about 1 km.
>
> The list shows the servers that your phone carried messages to in the last
> 7 days. A device can name any server. Choose only a server of a company that
> you trust, for example your employer, and check its name first.

Fill the list from `carriedServers`. Show each name completely. Do not let the
user type a name, and do not select one in advance.

### Switch for mobile data

> **Use mobile data**
>
> Forwarding also works without Wi-Fi. It uses at most about [1] MB of mobile
> data per day.

The library counts the received bytes and estimates a part of the sent ones.
The headers of the network packets are not in the count
(`docs/design.md`, Section 6.4).

### Delete

> **Delete stored messages**
>
> Deletes the messages that your phone holds for devices near you. Messages
> that were not yet forwarded are not sent by your phone.

### Section for a privacy policy

> **Forwarding messages of nearby devices**
>
> If you switch this function on, [app name] receives encrypted messages from
> Courier devices near you over Bluetooth and forwards them to the servers
> that these devices name. The operators of these servers are not [company],
> unless the device belongs to [company]. They receive your IP address, the
> time, the encrypted message, a changing identifier of the device and the
> signal strength. If you switch on location, they also receive your location,
> rounded to about 1 km. Only servers that you chose receive it exactly.
> Neither your phone nor [company] can read the messages.
>
> Your phone stores messages that wait for a connection for at most 24 hours,
> and the names of servers for at most 7 days. This data is not part of your
> phone backup. You can delete it in [place in the app].
>
> The legal basis is [your legal basis, for example consent]. You can withdraw
> your consent at any time by switching the function off.

### iOS Bluetooth usage text (`NSBluetoothAlwaysUsageDescription`)

> Forwards encrypted messages of devices near you to their servers.

## Forms of the app stores

The privacy forms of the app stores ask what your app collects and shares. The
table above gives the facts about this library. The rules of the stores for
this kind of function were not checked.
