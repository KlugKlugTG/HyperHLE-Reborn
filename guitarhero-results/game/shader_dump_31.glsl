precision highp int;
//EntryPoint slidefxPS
#define slidefxPS main
// Slideshow effect material

#ifdef GL_ES
precision highp float;
#endif

uniform highp sampler2D _texture;

varying vec2 v_TexCoord;

void main()
{
	gl_FragColor = texture2D(_texture, v_TexCoord);
}